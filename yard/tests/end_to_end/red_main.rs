use super::*;

// Order O6 (`docs/design/order.md`, section 4): what fails on a red main is
// main's, not the ticket's.

/// The PR at `head` with each check in `failed` failed on Actions run 1.
fn failing(head: &str, failed: &[&str]) -> yard::ports::github::PrSnapshot {
    let mut snapshot = FakeCodeHost::snapshot(&sha(head), CheckState::Failed);
    let check = snapshot.checks[0].clone();
    snapshot.checks = failed
        .iter()
        .map(|name| yard::ports::github::Check {
            name: name.to_string(),
            ..check.clone()
        })
        .collect();
    snapshot
}

/// A ticket whose PR at `c1` waited on its checks and now fails `failed`,
/// with main red at `m-red`, failing `on_main`.
fn failing_on_red_main(world: &World, failed: &[&str], on_main: &[&str]) -> TicketId {
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    assert!(matches!(
        world.run(ticket).outcome,
        Outcome::Wait {
            on: Wait::ChecksPending,
            ..
        }
    ));
    world.code_host.set_main_red("m-red", on_main);
    world
        .code_host
        .set_pr(PrNumber(1), failing("c1", failed))
        .unwrap();
    ticket
}

fn waits_main_red(outcome: &Outcome, what: &str) -> bool {
    matches!(outcome, Outcome::Wait { on: Wait::MainRed(on), .. } if on == what)
}

#[test]
fn a_head_failing_only_what_fails_on_a_red_main_waits_and_is_checked_again_once_it_is_green() {
    let world = World::new();
    let ticket = failing_on_red_main(&world, &["ci"], &["ci"]);

    let outcome = world.run(ticket).outcome;
    assert!(waits_main_red(&outcome, "ci"), "{outcome:?}");
    // Waiting again changes nothing: no rerun, fix or park.
    let outcome = world.run(ticket).outcome;
    assert!(waits_main_red(&outcome, "ci"), "{outcome:?}");
    assert!(world.code_host.reruns().is_empty());
    assert!(jobs_of(&world, JobKind::Fix).is_empty());
    assert!(!world.record(ticket).contains(&"parked".to_string()));
    // The wait holds `main:<repo>` for the ticket (D-147-1).
    let open = world.store.open_conditions().unwrap();
    let main = open.iter().find(|c| c.name == format!("main:{REPO}"));
    assert_eq!(main.map(|c| c.tickets.clone()), Some(vec![ticket]));

    // Main is green with its fix: merged in, checked, pushed and waited on.
    world.code_host.set_base(BaseCi::Green);
    world.git.set_merge_main(MergeMain::Merged(sha("m1")));
    assert_eq!(drive(&world, ticket), Outcome::Done);
    assert_eq!(
        from_ci_merge(&world.record(ticket), 3),
        [
            "wait_ci.merged_main_before_rerun",
            "check.done",
            "push.done"
        ]
    );
    assert_eq!(world.git.pushed(), [sha("c1"), sha("m1")]);
    assert!(world.code_host.reruns().is_empty());
    assert!(jobs_of(&world, JobKind::Fix).is_empty());
}

#[test]
fn a_head_waiting_on_a_red_main_keeps_waiting_while_a_newer_main_commit_runs_its_checks() {
    let world = World::new();
    let ticket = failing_on_red_main(&world, &["ci"], &["ci"]);
    let outcome = world.run(ticket).outcome;
    assert!(waits_main_red(&outcome, "ci"), "{outcome:?}");

    // A push to main starts its run: the live read of the new head lists
    // no failed check while that run is unfinished, and main reads pending.
    world.code_host.set_main_red("m-new", &[]);
    world.code_host.set_base(BaseCi::Pending);
    let outcome = world.run(ticket).outcome;
    assert!(
        matches!(
            outcome,
            Outcome::Wait {
                on: Wait::MainRed(_),
                ..
            }
        ),
        "{outcome:?}"
    );
    assert!(!world.record(ticket).contains(&"parked".to_string()));

    // Main goes green with its fix: merged in, checked again, no rerun,
    // fix job or park.
    world.code_host.set_base(BaseCi::Green);
    world.git.set_merge_main(MergeMain::Merged(sha("m1")));
    assert_eq!(drive(&world, ticket), Outcome::Done);
    assert_eq!(
        from_ci_merge(&world.record(ticket), 3),
        [
            "wait_ci.merged_main_before_rerun",
            "check.done",
            "push.done"
        ]
    );
    assert!(world.code_host.reruns().is_empty());
    assert!(jobs_of(&world, JobKind::Fix).is_empty());
    assert!(!world.record(ticket).contains(&"parked".to_string()));
}

#[test]
fn a_head_first_failing_what_fails_on_main_waits_while_a_newer_main_commit_runs() {
    use yard::ports::github::CommitCi;

    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    assert!(matches!(
        world.run(ticket).outcome,
        Outcome::Wait {
            on: Wait::ChecksPending,
            ..
        }
    ));
    // Main's newest commit is still running its push run and lists no
    // failed check; the commit before it is red on `ci`.
    world.code_host.set_main_red("m-new", &[]);
    world.code_host.set_base(BaseCi::Pending);
    world.code_host.set_history(vec![
        (sha("m-new"), CommitCi::Running("in_progress".to_string())),
        (sha("m-red"), CommitCi::Ended("failure (ci)".to_string())),
    ]);
    world.code_host.set_commit_failed("m-red", &["ci"]);
    world
        .code_host
        .set_pr(PrNumber(1), failing("c1", &["ci"]))
        .unwrap();

    // The ticket never waited on main before, and still waits now.
    let outcome = world.run(ticket).outcome;
    assert!(waits_main_red(&outcome, "ci"), "{outcome:?}");
    assert!(world.code_host.reruns().is_empty());
    assert!(jobs_of(&world, JobKind::Fix).is_empty());
    assert!(!world.record(ticket).contains(&"parked".to_string()));

    // A check that did not fail on main's newest red commit is the head's.
    world
        .code_host
        .set_pr(PrNumber(1), failing("c1", &["ci", "lint"]))
        .unwrap();
    let outcome = world.run(ticket).outcome;
    assert!(
        !matches!(
            outcome,
            Outcome::Wait {
                on: Wait::MainRed(_),
                ..
            }
        ),
        "{outcome:?}"
    );
}

#[test]
fn a_second_check_failing_on_main_later_joins_what_the_head_waits_on() {
    let world = World::new();
    let ticket = failing_on_red_main(&world, &["ci"], &["ci"]);
    let outcome = world.run(ticket).outcome;
    assert!(waits_main_red(&outcome, "ci"), "{outcome:?}");

    // `lint` fails on main too now, and on the head.
    world.code_host.set_main_red("m-red-2", &["ci", "lint"]);
    world
        .code_host
        .set_pr(PrNumber(1), failing("c1", &["ci", "lint"]))
        .unwrap();
    let outcome = world.run(ticket).outcome;
    assert!(waits_main_red(&outcome, "ci, lint"), "{outcome:?}");
    assert!(world.code_host.reruns().is_empty());
}

#[test]
fn a_head_failing_a_check_that_passes_on_a_red_main_goes_on_as_on_a_green_one() {
    let world = World::new();
    let ticket = failing_on_red_main(&world, &["ci", "lint"], &["ci"]);

    let rerun = Outcome::Wait {
        step: Step::WaitCi,
        on: Wait::Rerun,
    };
    assert_eq!(world.run(ticket).outcome, rerun);
    assert_eq!(world.code_host.reruns(), [sha("c1")]);
}

#[test]
fn only_main_checks_count_as_what_fails_on_a_red_main() {
    fn main_checks(world: &World) -> Conductor<'_> {
        let mut conductor = world.conductor("lane-a");
        conductor.repo_mut().main_checks = vec!["ci".to_string()];
        conductor
    }
    // `lint` fails on main, but main's redness is `ci`'s: a head failing
    // only `lint` is the ticket's to fix.
    let world = World::new();
    let ticket = failing_on_red_main(&world, &["lint"], &["ci", "lint"]);
    let outcome = main_checks(&world).run(ticket).unwrap().outcome;
    let rerun = Outcome::Wait {
        step: Step::WaitCi,
        on: Wait::Rerun,
    };
    assert_eq!(outcome, rerun);

    // A head failing only `ci` waits on main.
    let world = World::new();
    let ticket = failing_on_red_main(&world, &["ci"], &["ci", "lint"]);
    let outcome = main_checks(&world).run(ticket).unwrap().outcome;
    assert!(waits_main_red(&outcome, "ci"), "{outcome:?}");
    assert!(world.code_host.reruns().is_empty());
}

#[test]
fn a_fix_that_ends_blocked_on_a_red_main_counts_no_round_and_its_check_runs_again_once_main_is_green()
 {
    let world = World::publish_first();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![("The widget drops items.".to_string(), Cause::Implementation)],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    // The build's check passes; the fix's fails, as main's does.
    world
        .jobs
        .script(JobKind::Check, JobState::Succeeded, JobOutput::None);
    let output = local_failure(&["widgets::on_main"], &[]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);
    world
        .jobs
        .script(JobKind::Fix, JobState::Succeeded, JobOutput::None);
    let blocked = JobOutput::MainRed {
        what: "widgets::on_main fails on main".to_string(),
    };
    world.jobs.script(JobKind::Fix, JobState::Failed, blocked);
    // Main turns red once the fix round is under way.
    world.code_host.set_main_red("m-red", &["ci"]);

    let outcome = drive(&world, ticket);
    assert!(waits_main_red(&outcome, "ci"), "{outcome:?}");
    let record = world.record(ticket);
    let fixed = record.iter().position(|name| name == "fix.done").unwrap();
    assert_eq!(
        record[fixed..],
        ["fix.done", "check.failed", "check.main_red"]
    );
    let fixes = jobs_of(&world, JobKind::Fix);
    assert_eq!(fixes.len(), 2);
    assert!(fixes[1].brief.contains("Main is red"), "{}", fixes[1].brief);
    assert!(
        fixes[1].brief.contains("m-red: ci fail"),
        "{}",
        fixes[1].brief
    );
    assert!(!fixes[0].brief.contains("Main is red"));

    // Green: main is merged in and the check runs on the merge, with no
    // second repair and no new round.
    world.code_host.set_base(BaseCi::Green);
    world.git.set_merge_main(MergeMain::Merged(sha("m1")));
    assert_eq!(drive(&world, ticket), Outcome::Done);
    let record = world.record(ticket);
    let blocked = record.iter().position(|n| n == "check.main_red").unwrap();
    assert_eq!(
        record[blocked..blocked + 4],
        [
            "check.main_red",
            "wait_ci.merged_main_before_rerun",
            "check.done",
            "push.done"
        ]
    );
    assert_eq!(jobs_of(&world, JobKind::Fix).len(), 2);
    let rounds = record.iter().filter(|name| *name == "fix.done").count();
    assert_eq!(rounds, 1);
}

#[test]
fn a_local_failure_the_base_shares_while_main_is_red_waits_for_main_and_is_checked_again() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    // The failed test fails on the base too, and main's CI is red, so the
    // host is not at fault: no host ticket, no fix and no park.
    let output = local_failure(&["widgets::on_main"], &["widgets::on_main"]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);
    world.code_host.set_main_red("m-red", &["ci"]);

    let outcome = drive(&world, ticket);
    assert!(waits_main_red(&outcome, "ci"), "{outcome:?}");
    let record = world.record(ticket);
    assert_eq!(record.last().unwrap(), "check.main_red");
    assert!(!record.contains(&"parked".to_string()));
    assert!(jobs_of(&world, JobKind::Fix).is_empty());
    assert!(
        world
            .store
            .list_tickets()
            .unwrap()
            .iter()
            .all(|t| !t.title.starts_with("Host fails"))
    );

    world.code_host.set_base(BaseCi::Green);
    world.git.set_merge_main(MergeMain::Merged(sha("m1")));
    assert_eq!(drive(&world, ticket), Outcome::Done);
    let record = world.record(ticket);
    let blocked = record.iter().position(|n| n == "check.main_red").unwrap();
    assert_eq!(
        record[blocked + 1],
        "wait_ci.merged_main_before_rerun",
        "{record:?}"
    );
}

/// A ticket whose fix round's local check failed and whose repair is next,
/// with main red at `m-red`, failing `ci`. The repair jobs are the caller's
/// to script.
fn repair_due_on_red_main(world: &World) -> TicketId {
    let ticket = world.ticket(TicketKind::Task, &[]);
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![("The widget drops items.".to_string(), Cause::Implementation)],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    world
        .jobs
        .script(JobKind::Check, JobState::Succeeded, JobOutput::None);
    let output = local_failure(&["widgets::on_main"], &[]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);
    world
        .jobs
        .script(JobKind::Fix, JobState::Succeeded, JobOutput::None);
    world.code_host.set_main_red("m-red", &["ci"]);
    ticket
}

fn blocked_on_main() -> JobOutput {
    JobOutput::MainRed {
        what: "widgets::on_main fails on main".to_string(),
    }
}

#[test]
fn a_repair_retried_after_a_refusal_that_ends_blocked_on_main_counts_no_round_and_does_not_park() {
    let world = World::new();
    let ticket = repair_due_on_red_main(&world);
    // The repair's first job never reaches a model; its retry is blocked.
    refused(&world, JobKind::Fix);
    world
        .jobs
        .script(JobKind::Fix, JobState::Failed, blocked_on_main());

    let outcome = drive(&world, ticket);
    assert!(waits_main_red(&outcome, "ci"), "{outcome:?}");
    let record = world.record(ticket);
    assert_eq!(record.last().unwrap(), "check.main_red");
    assert!(!record.contains(&"parked".to_string()));
    assert_eq!(retries(&world, ticket).len(), 1);
    assert_eq!(jobs_of(&world, JobKind::Fix).len(), 3);
    assert_eq!(record.iter().filter(|name| *name == "fix.done").count(), 1);
}

#[test]
fn a_repair_that_fails_for_another_reason_parks_after_one_job() {
    let world = World::new();
    let ticket = repair_due_on_red_main(&world);
    world
        .jobs
        .script(JobKind::Fix, JobState::Failed, JobOutput::None);

    let Outcome::Park(report) = drive(&world, ticket) else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::JobFailed);
    assert_eq!(jobs_of(&world, JobKind::Fix).len(), 2);
}

#[test]
fn a_repair_blocked_on_main_waits_through_a_pending_main_and_goes_on_only_when_it_is_green() {
    let world = World::new();
    let ticket = repair_due_on_red_main(&world);
    world
        .jobs
        .script(JobKind::Fix, JobState::Failed, blocked_on_main());
    let outcome = drive(&world, ticket);
    assert!(waits_main_red(&outcome, "ci"), "{outcome:?}");
    let checks = jobs_of(&world, JobKind::Check).len();

    // Main has a new commit whose checks are still running, none failed
    // yet: it is not green, so the ticket keeps waiting.
    world.code_host.set_main_red("m-new", &[]);
    world.code_host.set_base(BaseCi::Pending);
    world.git.set_merge_main(MergeMain::Merged(sha("m1")));
    let outcome = world.run(ticket).outcome;
    assert!(
        matches!(
            outcome,
            Outcome::Wait {
                on: Wait::MainRed(_),
                ..
            }
        ),
        "{outcome:?}"
    );
    assert_eq!(jobs_of(&world, JobKind::Check).len(), checks);
    assert!(
        !world
            .record(ticket)
            .contains(&"wait_ci.merged_main_before_rerun".to_string())
    );

    world.code_host.set_base(BaseCi::Green);
    assert_eq!(drive(&world, ticket), Outcome::Done);
    assert!(
        world
            .record(ticket)
            .contains(&"wait_ci.merged_main_before_rerun".to_string())
    );
}

/// repos.md section 4: a check that is still running is not red, nor is one
/// that failed outside `main_checks`. A wait on a red main ends once the
/// counted failure is gone, though an unrelated check still runs.
#[test]
fn a_repair_blocked_on_main_goes_on_when_only_an_outside_check_failed_and_others_still_run() {
    let world = World::new();
    let ticket = repair_due_on_red_main(&world);
    world
        .jobs
        .script(JobKind::Fix, JobState::Failed, blocked_on_main());
    let mut conductor = world.conductor("lane-a");
    conductor.repo_mut().main_checks = vec!["ci".to_string()];
    let outcome = drive_with(&world, &conductor, ticket);
    assert!(waits_main_red(&outcome, "ci"), "{outcome:?}");

    // `nightly` failed on main's new head and another check still runs: GitHub
    // reads it as pending, and no check of `main_checks` failed.
    world.code_host.set_main_red("m-new", &["nightly"]);
    world.code_host.set_base(BaseCi::Pending);
    world.git.set_merge_main(MergeMain::Merged(sha("m1")));
    drive_with(&world, &conductor, ticket);
    assert!(
        world
            .record(ticket)
            .contains(&"wait_ci.merged_main_before_rerun".to_string())
    );
}

#[test]
fn a_head_failing_what_failed_on_a_main_still_running_other_checks_waits_for_it() {
    let world = World::new();
    let ticket = failing_on_red_main(&world, &["ci"], &["ci"]);
    // GitHub reports a main with one failed and one running check as pending.
    world.code_host.set_base(BaseCi::Pending);

    let outcome = world.run(ticket).outcome;
    assert!(waits_main_red(&outcome, "ci"), "{outcome:?}");
    assert!(world.code_host.reruns().is_empty());
    assert!(jobs_of(&world, JobKind::Fix).is_empty());
}

#[test]
fn a_ticket_that_stops_waiting_on_main_while_main_stays_red_stops_holding_its_condition() {
    let world = World::new();
    let ticket = failing_on_red_main(&world, &["ci"], &["ci"]);
    let holders = |world: &World| {
        let open = world.store.open_conditions().unwrap();
        let main = open.iter().find(|c| c.name == format!("main:{REPO}"));
        main.map(|c| c.tickets.clone())
    };
    let outcome = world.run(ticket).outcome;
    assert!(waits_main_red(&outcome, "ci"), "{outcome:?}");
    assert_eq!(holders(&world), Some(vec![ticket]));

    // Main's newest red commit now fails `lint` and passes `ci`, so the
    // head's `ci` failure is its own again and goes the normal way.
    world.code_host.set_main_red("m-red-2", &["lint"]);
    let rerun = Outcome::Wait {
        step: Step::WaitCi,
        on: Wait::Rerun,
    };
    assert_eq!(world.run(ticket).outcome, rerun);
    assert_eq!(holders(&world), None);
}

/// The limit message the quota tests' jobs print, with the reset they
/// capture.
const LIMIT: &str = r"usage limit reached(?: until (?P<reset>\d+))?";

/// `world`'s conductor, with [`LIMIT`] as the one limit pattern.
pub(super) fn with_limits(world: &World) -> Conductor<'_> {
    let mut conductor = world.conductor("lane-a");
    conductor.config_mut().quota.limit_patterns = vec![LIMIT.to_string()];
    conductor
}

/// A `kind` job that fails on its provider's limit, with `text` its output.
fn hits_limit(world: &World, kind: JobKind, text: &str) {
    world
        .jobs
        .script_text(kind, JobState::Failed, JobOutput::None, text);
}

/// The models of the ticket's `kind` jobs, oldest first.
fn models_of(world: &World, ticket: TicketId, kind: JobKind) -> Vec<String> {
    let jobs = world.store.jobs(ticket).unwrap();
    jobs.into_iter()
        .filter(|job| job.kind == kind)
        .filter_map(|job| job.model)
        .collect()
}

/// The `rule` of each of the ticket's `job.retried`, oldest first.
fn retry_rules(world: &World, ticket: TicketId) -> Vec<String> {
    retries(world, ticket)
        .iter()
        .map(|retry| retry["rule"].as_str().unwrap().to_string())
        .collect()
}

pub(super) fn holders_of(world: &World, name: &str) -> Option<Vec<TicketId>> {
    let open = world.store.open_conditions().unwrap();
    open.into_iter()
        .find(|open| open.name == name)
        .map(|open| open.tickets)
}

/// M2 (moved from M1, D-56-1): with every entry of the ticket's tier
/// depleted, the ticket waits on `quota:build` and no other tier's entry is
/// used.
#[test]
fn with_every_entry_of_its_tier_depleted_a_ticket_waits_and_takes_no_other_tier() {
    let world = World::new();
    world
        .jobs
        .use_list(JobKind::Build, Tier::Normal, vec![entry("a-medium", "a")]);
    let deep = vec![entry("d-large", "d"), entry("e-large", "e")];
    world.jobs.use_list(JobKind::Build, Tier::Deep, deep);
    let later = Timestamp(10_000_000);
    world.store.quota_depleted("p-d", later).unwrap();
    world.store.quota_depleted("p-e", later).unwrap();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .store
        .set_tier(ticket, Tier::Deep, "surveyor")
        .unwrap();

    let outcome = with_limits(&world).run(ticket).unwrap().outcome;

    let Outcome::Wait {
        step: Step::Build,
        on: Wait::Quota(JobKind::Build, out),
    } = &outcome
    else {
        panic!("expected a quota wait at the build: {outcome:?}");
    };
    assert_eq!(out.len(), 2, "{out:?}");
    assert!(models_of(&world, ticket, JobKind::Build).is_empty());
    assert!(!world.job_kinds().contains(&JobKind::Build));
    assert!(!world.record(ticket).contains(&"parked".to_string()));
    assert_eq!(holders_of(&world, "quota:build"), Some(vec![ticket]));
    let open = world.store.open_conditions().unwrap();
    let detail = open[0].detail.as_deref().unwrap();
    assert!(detail.contains("p-d depleted until"), "{detail}");
}

/// F-3290: a ticket whose first job was ended unstarted for want of an
/// entry has started no work, so a `critical` reading still keeps it from
/// launching on the next pass: the pass waits again and runs no job.
#[test]
fn a_first_job_that_waited_on_critical_quota_waits_again_on_the_next_pass() {
    let world = World::new();
    // The ticket's first job is its questions pass: it and the build share
    // the one entry whose provider is critical.
    for kind in [JobKind::Questions, JobKind::Build] {
        world
            .jobs
            .use_list(kind, Tier::Normal, vec![entry("c-1", "c")]);
    }
    world
        .store
        .set_quota_reading(&yard::store::QuotaReading {
            provider: "p-c".to_string(),
            status: "critical".to_string(),
            left: Some(5),
            resets_at: None,
            at: Timestamp(1_000),
            source: "feed".to_string(),
            service: None,
            label: None,
            period_minutes: None,
            left_hundredths: None,
        })
        .unwrap();
    let ticket = world.ticket(TicketKind::Task, &[]);

    for pass in 1..=2 {
        let outcome = with_limits(&world).run(ticket).unwrap().outcome;
        assert!(
            matches!(
                outcome,
                Outcome::Wait {
                    on: Wait::Quota(JobKind::Questions, _),
                    ..
                }
            ),
            "pass {pass}: {outcome:?}"
        );
    }
    assert!(world.job_kinds().is_empty(), "{:?}", world.job_kinds());
}

/// A job that fails on its provider's limit marks the provider depleted
/// until the reset its message gives, and starts again on the next entry as
/// `job.retried` with `rule` `quota`.
#[test]
fn a_limit_failure_moves_the_next_job_to_the_second_entry() {
    let world = World::new();
    let list = vec![entry("a-1", "a"), entry("b-1", "b")];
    world.jobs.use_list(JobKind::Build, Tier::Normal, list);
    let ticket = world.ticket(TicketKind::Task, &[]);
    hits_limit(&world, JobKind::Build, "usage limit reached until 7200\n");

    let outcome = with_limits(&world).run(ticket).unwrap().outcome;

    assert_eq!(outcome, Outcome::Done);
    assert_eq!(models_of(&world, ticket, JobKind::Build), ["a-1", "b-1"]);
    assert_eq!(retry_rules(&world, ticket), ["quota"]);
    let reading = world.store.quota_readings().unwrap();
    assert_eq!(reading.len(), 1);
    assert_eq!(reading[0].provider, "p-a");
    assert_eq!(reading[0].status, "depleted");
    assert_eq!(reading[0].resets_at, Some(Timestamp(7_200_000)));
    // A later ticket's build skips the depleted entry from the start.
    let next = world.ticket(TicketKind::Task, &[]);
    assert_eq!(
        with_limits(&world).run(next).unwrap().outcome,
        Outcome::Done
    );
    assert_eq!(models_of(&world, next, JobKind::Build), ["b-1"]);
}

/// A provider with no reading is tried after one known to have room, and a
/// limit on the known one retries on the unknown one, earlier in the list.
#[test]
fn a_limit_on_the_healthy_entry_retries_on_the_unknown_one_before_it() {
    let world = World::new();
    let list = vec![entry("u-1", "u"), entry("h-1", "h")];
    world.jobs.use_list(JobKind::Build, Tier::Normal, list);
    world
        .store
        .set_quota_reading(&yard::store::QuotaReading {
            provider: "p-h".to_string(),
            status: "healthy".to_string(),
            left: Some(80),
            resets_at: None,
            at: Timestamp(1_000),
            source: "feed".to_string(),
            service: None,
            label: None,
            period_minutes: None,
            left_hundredths: None,
        })
        .unwrap();
    let ticket = world.ticket(TicketKind::Task, &[]);
    hits_limit(&world, JobKind::Build, "usage limit reached\n");

    assert_eq!(
        with_limits(&world).run(ticket).unwrap().outcome,
        Outcome::Done
    );

    assert_eq!(models_of(&world, ticket, JobKind::Build), ["h-1", "u-1"]);
    assert_eq!(retry_rules(&world, ticket), ["quota"]);
    // No reset in the message: out for `backoff_minutes` from now.
    let reading = world.store.quota_readings().unwrap();
    // The feed's reading is kept beside the job's, which is the one that holds.
    let healthy = reading
        .iter()
        .find(|r| r.provider == "p-h" && r.source == "job")
        .unwrap();
    assert_eq!(healthy.status, "depleted");
    assert_eq!(healthy.resets_at, Some(Timestamp(1_000 + 30 * 60_000)));
}

/// models.md M3: a limit whose message gives no reset takes the feed's
/// reset time for the provider, not `backoff_minutes`.
#[test]
fn a_limit_with_no_reset_in_its_message_takes_the_feeds_reset() {
    let world = World::new();
    let list = vec![entry("h-1", "h"), entry("u-1", "u")];
    world.jobs.use_list(JobKind::Build, Tier::Normal, list);
    let reading = |provider: &str, left, reset| yard::store::QuotaReading {
        provider: provider.to_string(),
        status: "healthy".to_string(),
        left: Some(left),
        resets_at: Some(Timestamp(reset)),
        at: Timestamp(1_000),
        source: "feed".to_string(),
        service: None,
        label: None,
        period_minutes: None,
        left_hundredths: None,
    };
    let feed = [
        reading("p-h", 40, 9_000_000),
        reading("p-h#weekly", 40, 9_000_000),
        reading("p-h#session", 60, 4_000_000),
    ];
    world.store.set_feed_readings(&feed).unwrap();
    let ticket = world.ticket(TicketKind::Task, &[]);
    hits_limit(&world, JobKind::Build, "usage limit reached\n");

    assert_eq!(
        with_limits(&world).run(ticket).unwrap().outcome,
        Outcome::Done
    );

    assert_eq!(models_of(&world, ticket, JobKind::Build), ["h-1", "u-1"]);
    let readings = world.store.quota_readings().unwrap();
    let hit = readings
        .iter()
        .find(|r| r.provider == "p-h" && r.source == "job")
        .unwrap();
    assert_eq!(
        (hit.status.as_str(), hit.source.as_str()),
        ("depleted", "job")
    );
    assert_eq!(hit.resets_at, Some(Timestamp(9_000_000)));
}

/// models.md section 2, D-183-1: a limit whose message gives no reset takes
/// the reset of the quota of the entry the job ran on, from the list its
/// pipeline node named (`models = "diagnose"`), not its kind's list. The
/// node's list has the entry on `weekly`; the build list has the same model
/// on `session`.
#[test]
fn a_limit_on_a_node_s_own_list_takes_the_reset_of_that_entry_s_quota() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .jobs
        .use_list(JobKind::Build, Tier::Normal, vec![entry("h-1", "h")]);
    let reading = |provider: &str, reset| yard::store::QuotaReading {
        provider: provider.to_string(),
        status: "healthy".to_string(),
        left: Some(40),
        resets_at: Some(Timestamp(reset)),
        at: Timestamp(1_000),
        source: "feed".to_string(),
        service: None,
        label: None,
        period_minutes: None,
        left_hundredths: None,
    };
    world
        .store
        .set_feed_readings(&[
            reading("p-h", 4_000_000),
            reading("p-h#weekly", 9_000_000),
            reading("p-h#session", 4_000_000),
        ])
        .unwrap();
    hits_limit(&world, JobKind::Build, "usage limit reached\n");
    let on = |quota_key: &str| {
        let listed = yard::config::Model {
            model: "h-1".to_string(),
            effort: None,
            family: "h".to_string(),
            provider: Some("p-h".to_string()),
            quota_key: Some(quota_key.to_string()),
            display: None,
            harness: None,
            equal: false,
        };
        yard::config::Step(yard::config::Tiers {
            small: vec![listed.clone()],
            normal: vec![listed.clone()],
            deep: vec![listed],
        })
    };
    let text = FORMAT_PIPELINE
        .replace("RECEIPT", "receipt = false")
        .replace(
            "brief = \"build\"\ndone = \"format\"",
            "brief = \"build\"\nmodels = \"diagnose\"\ndone = \"format\"",
        );
    let mut conductor = with_limits(&world);
    conductor.config_mut().models.build = on("session");
    conductor.config_mut().models.diagnose = on("weekly");
    use_pipelines(
        &mut conductor,
        yard::conductor::pipeline_load::RepoPipelines {
            loaded: yard::conductor::pipeline_load::load(&text).unwrap(),
            setting: Some(yard::conductor::pipeline_load::PipelineSetting::One(
                "fmt".to_string(),
            )),
        },
    );

    conductor.run(ticket).unwrap();

    assert_eq!(models_of(&world, ticket, JobKind::Build), ["h-1"]);
    let readings = world.store.quota_readings().unwrap();
    let hit = readings
        .iter()
        .find(|r| r.provider == "p-h" && r.source == "job")
        .unwrap();
    assert_eq!(hit.status, "depleted");
    assert_eq!(hit.resets_at, Some(Timestamp(9_000_000)));
}

/// A single-table config with no `provider`: the entry draws on
/// `model:<model>`. Its limit makes the ticket wait, and a second ticket
/// waits too, with no job started to fail.
#[test]
fn a_single_entry_with_no_provider_that_hits_a_limit_waits_and_fails_no_second_job() {
    let world = World::new();
    let only = yard::ports::job_runner::live::Model {
        model: "m-1".to_string(),
        effort: None,
        family: "a".to_string(),
        provider: "model:m-1".to_string(),
        quota_key: None,
        harness: None,
        equal: false,
    };
    world
        .jobs
        .use_list(JobKind::Build, Tier::Normal, vec![only]);
    let first = world.ticket(TicketKind::Task, &[]);
    let second = world.ticket(TicketKind::Task, &[]);
    hits_limit(&world, JobKind::Build, "usage limit reached\n");

    let conductor = with_limits(&world);
    let waits = |outcome: Outcome| {
        matches!(
            outcome,
            Outcome::Wait {
                step: Step::Build,
                on: Wait::Quota(JobKind::Build, _),
            }
        )
    };
    assert!(waits(conductor.run(first).unwrap().outcome));
    assert!(waits(conductor.run(second).unwrap().outcome));

    assert_eq!(models_of(&world, first, JobKind::Build), ["m-1"]);
    assert!(models_of(&world, second, JobKind::Build).is_empty());
    assert_eq!(count(&world, JobKind::Build), 1);
    assert_eq!(retry_rules(&world, first), ["quota"]);
    let reading = world.store.quota_readings().unwrap();
    assert_eq!(reading[0].provider, "model:m-1");
    assert_eq!(holders_of(&world, "quota:build"), Some(vec![first, second]));
    for ticket in [first, second] {
        assert!(!world.record(ticket).contains(&"parked".to_string()));
    }

    // After the backoff both build, and the condition closes.
    world.clock.advance(Duration::from_secs(31 * 60));
    assert_eq!(conductor.run(first).unwrap().outcome, Outcome::Done);
    assert_eq!(conductor.run(second).unwrap().outcome, Outcome::Done);
    assert_eq!(holders_of(&world, "quota:build"), None);
}

/// A hub refusal never reached a model: it is retried once on the same
/// entry, marks no provider, and a limit retry does not spend it.
#[test]
fn a_hub_refusal_is_retried_once_on_the_same_model() {
    let world = World::new();
    let list = vec![entry("a-1", "a"), entry("b-1", "b")];
    world.jobs.use_list(JobKind::Build, Tier::Normal, list);
    let ticket = world.ticket(TicketKind::Task, &[]);
    hits_limit(&world, JobKind::Build, "usage limit reached\n");
    refused(&world, JobKind::Build);

    assert_eq!(
        with_limits(&world).run(ticket).unwrap().outcome,
        Outcome::Done
    );

    assert_eq!(
        models_of(&world, ticket, JobKind::Build),
        ["a-1", "b-1", "b-1"]
    );
    assert_eq!(
        retry_rules(&world, ticket),
        ["quota", "hub_rejected_prompt"]
    );
    let reading = world.store.quota_readings().unwrap();
    assert_eq!(reading.len(), 1, "{reading:?}");
}

/// F-1209, F-1213: a quota retry never takes an entry the job already hit a
/// limit on. With no backoff the reading never keeps the entry out, so the
/// bound is the list's length: one entry is started once, and the pass waits.
#[test]
fn a_limit_with_no_backoff_does_not_start_the_same_entry_again() {
    let world = World::new();
    world
        .jobs
        .use_list(JobKind::Build, Tier::Normal, vec![entry("a-1", "a")]);
    let ticket = world.ticket(TicketKind::Task, &[]);
    hits_limit(&world, JobKind::Build, "usage limit reached\n");
    let mut conductor = with_limits(&world);
    conductor.config_mut().quota.backoff_minutes = 0;

    let outcome = conductor.run(ticket).unwrap().outcome;

    let Outcome::Wait {
        step: Step::Build,
        on: Wait::Quota(JobKind::Build, out),
    } = &outcome
    else {
        panic!("expected a quota wait at the build: {outcome:?}");
    };
    assert_eq!(out, &["a-1 hit its limit on this job".to_string()]);
    assert_eq!(models_of(&world, ticket, JobKind::Build), ["a-1"]);
    assert_eq!(retry_rules(&world, ticket), ["quota"]);
    assert!(!world.record(ticket).contains(&"parked".to_string()));
    // The next pass is a new job: it may start the entry again.
    assert_eq!(conductor.run(ticket).unwrap().outcome, Outcome::Done);
    assert_eq!(models_of(&world, ticket, JobKind::Build), ["a-1", "a-1"]);
}

/// The same with two entries: each is started once, in list order, and the
/// pass then waits though both readings have already lapsed.
#[test]
fn a_limit_on_every_entry_with_no_backoff_ends_after_the_list_s_length() {
    let world = World::new();
    let list = vec![entry("a-1", "a"), entry("b-1", "b")];
    world.jobs.use_list(JobKind::Build, Tier::Normal, list);
    let ticket = world.ticket(TicketKind::Task, &[]);
    hits_limit(&world, JobKind::Build, "usage limit reached\n");
    hits_limit(&world, JobKind::Build, "usage limit reached\n");
    let mut conductor = with_limits(&world);
    conductor.config_mut().quota.backoff_minutes = 0;

    let outcome = conductor.run(ticket).unwrap().outcome;

    assert!(
        matches!(
            outcome,
            Outcome::Wait {
                on: Wait::Quota(JobKind::Build, _),
                ..
            }
        ),
        "{outcome:?}"
    );
    assert_eq!(models_of(&world, ticket, JobKind::Build), ["a-1", "b-1"]);
    assert_eq!(retry_rules(&world, ticket), ["quota", "quota"]);
}

/// F-1211: tickets waiting on different providers under one `quota:<step>`
/// are all named by its alert, whichever waited last.
#[test]
fn a_quota_wait_names_the_providers_of_every_ticket_that_holds_it() {
    let world = World::new();
    world
        .jobs
        .use_list(JobKind::Build, Tier::Small, vec![entry("s-1", "s")]);
    world
        .jobs
        .use_list(JobKind::Build, Tier::Deep, vec![entry("d-1", "d")]);
    let later = Timestamp(10_000_000);
    world.store.quota_depleted("p-s", later).unwrap();
    world.store.quota_depleted("p-d", later).unwrap();
    let small = world.ticket(TicketKind::Task, &[]);
    let deep = world.ticket(TicketKind::Task, &[]);
    world
        .store
        .set_tier(small, Tier::Small, "surveyor")
        .unwrap();
    world.store.set_tier(deep, Tier::Deep, "surveyor").unwrap();

    let conductor = with_limits(&world);
    conductor.run(small).unwrap();
    conductor.run(deep).unwrap();
    conductor.run(small).unwrap();

    assert_eq!(holders_of(&world, "quota:build"), Some(vec![small, deep]));
    let open = world.store.open_conditions().unwrap();
    let detail = open[0].detail.as_deref().unwrap();
    assert!(detail.contains("p-s depleted until"), "{detail}");
    assert!(detail.contains("p-d depleted until"), "{detail}");

    // A provider that is back leaves the sentence, and the other stays.
    world.clock.step(later);
    world
        .store
        .quota_depleted("p-d", Timestamp(20_000_000))
        .unwrap();
    conductor.run(deep).unwrap();
    let open = world.store.open_conditions().unwrap();
    let detail = open[0].detail.as_deref().unwrap();
    assert!(!detail.contains("p-s depleted"), "{detail}");
    assert!(detail.contains("p-d depleted until"), "{detail}");
}

/// F-1238: a builtin harness writes its limit message to its error output
/// and leaves the job's text empty: the message is read there, and the
/// next job starts on the second entry.
#[test]
fn a_limit_message_in_the_harness_error_output_moves_the_next_job() {
    let world = World::new();
    let list = vec![entry("a-1", "a"), entry("b-1", "b")];
    world.jobs.use_list(JobKind::Build, Tier::Normal, list);
    let ticket = world.ticket(TicketKind::Task, &[]);
    hits_limit(&world, JobKind::Build, "");
    world
        .jobs
        .script_errors(JobKind::Build, "provider error: usage limit reached\n");

    let outcome = with_limits(&world).run(ticket).unwrap().outcome;

    assert_eq!(outcome, Outcome::Done);
    assert_eq!(models_of(&world, ticket, JobKind::Build), ["a-1", "b-1"]);
    assert_eq!(retry_rules(&world, ticket), ["quota"]);
    let reading = world.store.quota_readings().unwrap();
    assert_eq!(reading[0].provider, "p-a");
}

/// The observed Cursor error needs no configured pattern: a failed review
/// moves to the next provider instead of parking for a role.
#[test]
fn a_cursor_out_of_usage_review_retries_on_the_next_provider() {
    let world = World::new();
    world.jobs.use_list(
        JobKind::Review,
        Tier::Normal,
        vec![entry("b-1", "b"), entry("c-1", "c")],
    );
    let ticket = world.ticket(TicketKind::Task, &[]);
    hits_limit(&world, JobKind::Review, "");
    world.jobs.script_errors(JobKind::Review, "Increase limits for faster responses: You're out of usage. Switch to Auto, or increase your limit to continue.");

    let outcome = world.conductor("lane-a").run(ticket).unwrap().outcome;

    assert_eq!(outcome, Outcome::Done);
    assert_eq!(models_of(&world, ticket, JobKind::Review), ["b-1", "c-1"]);
    assert_eq!(retry_rules(&world, ticket), ["quota"]);
    let reading = world.store.quota_readings().unwrap();
    assert_eq!(reading[0].provider, "p-b");
    assert_eq!(reading[0].status, "depleted");
    assert_eq!(reading[0].resets_at, Some(Timestamp(1_000 + 30 * 60_000)));
    assert!(!world.record(ticket).contains(&"parked".to_string()));
}

/// F-1244: a failed job's output that cannot be read is an error of the
/// pass, not a job that hit no limit: nothing is parked, and the next pass
/// reads it again.
#[test]
fn an_unreadable_failed_job_output_parks_nothing_and_marks_nothing() {
    let world = World::new();
    let list = vec![entry("a-1", "a"), entry("b-1", "b")];
    world.jobs.use_list(JobKind::Build, Tier::Normal, list);
    let ticket = world.ticket(TicketKind::Task, &[]);
    hits_limit(&world, JobKind::Build, "");
    // A directory where the error output should be a file.
    let dir = hermetic::temp_root().display().to_string();
    world.jobs.script_errors_at(JobKind::Build, &dir);

    let error = with_limits(&world).run(ticket).unwrap_err();

    assert!(error.to_string().contains("cannot be read"), "{error}");
    assert!(!world.record(ticket).contains(&"parked".to_string()));
    assert!(world.store.quota_readings().unwrap().is_empty());
}

/// F-1240: a hub refusal retries on the entry it ran on, though an entry
/// before it has come back from its limit while the job ran.
#[test]
fn a_hub_refusal_is_retried_on_its_entry_though_the_first_entry_is_back() {
    let world = World::new();
    let list = vec![entry("a-1", "a"), entry("b-1", "b")];
    world.jobs.use_list(JobKind::Build, Tier::Normal, list);
    world.store.quota_depleted("p-a", Timestamp(5_000)).unwrap();
    let ticket = world.ticket(TicketKind::Task, &[]);
    refused(&world, JobKind::Build);
    let clock = world.clock.clone();
    world
        .jobs
        .on_start(JobKind::Build, move |_| clock.step(Timestamp(10_000)));

    assert_eq!(
        with_limits(&world).run(ticket).unwrap().outcome,
        Outcome::Done
    );

    assert_eq!(models_of(&world, ticket, JobKind::Build), ["b-1", "b-1"]);
    assert_eq!(retry_rules(&world, ticket), ["hub_rejected_prompt"]);
}

/// The fake runner as a pass sees it once review trust is on: each review
/// and verify record is written as `by`, as the review worker's are, and
/// the review job after the first `reviews` fails, so a pass whose records
/// do not count ends instead of reviewing the same head forever. With
/// `trust_at_behaviour`, trust is off until the behaviour job starts, which
/// turns it on there: records before it have no actor.
pub(super) struct RecordedBy<'a> {
    inner: &'a FakeJobRunner,
    store: &'a Store,
    by: Option<&'a str>,
    reviews: usize,
    started: Cell<usize>,
    trust_at_behaviour: Option<&'a Store>,
    /// Records carry `by` only once trust is on, as a lane's had no actor
    /// before it.
    once_trusted: bool,
}

impl JobRunner for RecordedBy<'_> {
    fn pick(&self, spec: &JobSpec) -> Option<yard::ports::job_runner::Pick> {
        self.inner.pick(spec)
    }

    fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
        if let Some(store) = self.trust_at_behaviour
            && spec.kind == JobKind::Behaviour
            && !store.review_trusted().unwrap()
        {
            store.trust_reviews("admin").unwrap();
        }
        // As the review worker's runner and yardd's handler of its answer do:
        // the launch's nonce goes on the row as it goes out, and the job's
        // receipt is written from the worker's `started`, which carries it.
        let marks = self.recorded_by(spec.kind).is_some();
        let head = spec.head.clone().unwrap_or(CommitSha(String::new()));
        let nonce = marks.then(|| self.store.order_review(key, &head).unwrap());
        let started = (|| {
            if spec.kind == JobKind::Review {
                if self.started.get() == self.reviews {
                    return Err(died());
                }
                self.started.set(self.started.get() + 1);
            }
            self.inner.start(key, spec)
        })();
        if let (Some(nonce), Ok(_)) = (nonce, &started) {
            let answer = yard::store::ReviewAnswer {
                key: key.to_string(),
                nonce,
                head: head.0,
            };
            let how = yard::store::ReceiptAnswer::Started;
            self.store
                .record_receipt(&answer, how, "worker:review@test", 0)
                .unwrap()
                .unwrap();
        }
        started
    }

    fn find(&self, key: &str) -> Result<Option<JobHandle>, PortError> {
        self.inner.find(key)
    }

    fn stop(&self, key: &str) -> Result<(), PortError> {
        self.inner.stop(key)
    }

    fn wait(&self, job: &JobHandle) -> Result<JobState, PortError> {
        self.inner.wait(job)
    }

    fn result(&self, job: &JobHandle) -> Result<JobResult, PortError> {
        self.inner.result(job)
    }

    fn recorded_by(&self, kind: JobKind) -> Option<String> {
        let reviews = matches!(kind, JobKind::Review | JobKind::Behaviour | JobKind::Verify);
        let trusted = self
            .trust_at_behaviour
            .or(self.once_trusted.then_some(self.store))
            .is_none_or(|store| store.review_trusted().unwrap());
        self.by.filter(|_| reviews && trusted).map(str::to_string)
    }
}

/// The actors of the ticket's `review.done` records, oldest first.
fn review_actors(world: &World, ticket: TicketId) -> Vec<Option<String>> {
    let rows = world.store.events(ticket).unwrap();
    rows.into_iter()
        .filter(|row| row.name == "review.done")
        .map(|row| row.payload["by"].as_str().map(str::to_string))
        .collect()
}

/// Identities 6: once `yard review trust-on` has run, the review worker's
/// records take the ticket to the merge and `yard/review` is posted on its
/// head; a record written as admin, or with no actor, does not count, so the
/// head is reviewed again and nothing is posted; one from a lane or a
/// lane-host worker is refused and never written.
#[test]
fn after_trust_on_only_the_review_workers_records_post_yard_review() {
    let world = World::new();
    world.store.trust_reviews("admin").unwrap();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let jobs = RecordedBy {
        inner: &world.jobs,
        store: &world.store,
        by: Some("worker:review"),
        reviews: usize::MAX,
        started: Cell::new(0),
        trust_at_behaviour: None,
        once_trusted: false,
    };
    let report = world.conductor_over("lane-a", &jobs).run(ticket).unwrap();
    assert_eq!(report, done());
    assert_eq!(
        world.code_host.statuses(),
        [(sha("c1"), ReviewStatus::Approved)]
    );
    let by = Some("worker:review".to_string());
    assert_eq!(review_actors(&world, ticket), [by.clone(), by]);

    for written in [None, Some("admin")] {
        let world = World::new();
        world.store.trust_reviews("admin").unwrap();
        let ticket = world.ticket(TicketKind::Task, &[]);
        let jobs = RecordedBy {
            inner: &world.jobs,
            store: &world.store,
            by: written,
            reviews: 1,
            started: Cell::new(0),
            trust_at_behaviour: None,
            once_trusted: false,
        };
        let _ = world.conductor_over("lane-a", &jobs).run(ticket);
        assert_eq!(world.code_host.statuses(), [], "{written:?}");
        // Its record is kept with its real actor, and the head is reviewed
        // again, which is the second review this runner refuses.
        let actors = review_actors(&world, ticket);
        assert!(!actors.is_empty(), "{written:?}");
        assert!(
            actors.iter().all(|by| by.as_deref() == written),
            "{written:?}: {actors:?}"
        );
        assert!(!world.record(ticket).contains(&"merge.done".to_string()));
    }

    for refused in ["lane:t-1", "worker:box"] {
        let world = World::new();
        world.store.trust_reviews("admin").unwrap();
        let ticket = world.ticket(TicketKind::Task, &[]);
        let jobs = RecordedBy {
            inner: &world.jobs,
            store: &world.store,
            by: Some(refused),
            reviews: 1,
            started: Cell::new(0),
            trust_at_behaviour: None,
            once_trusted: false,
        };
        let _ = world.conductor_over("lane-a", &jobs).run(ticket);
        assert_eq!(world.code_host.statuses(), [], "{refused}");
        assert_eq!(review_actors(&world, ticket), [], "{refused}");
    }
}

/// D-63-1, item 3: a ticket past review when trust-on runs has no record
/// that counts, so its head is reviewed again before the merge, and only
/// the review worker's records post `yard/review`.
#[test]
fn a_ticket_reviewed_before_trust_on_is_reviewed_again_on_the_same_head() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    // The first review runs as today, with no actor; trust-on comes as the
    // behaviour review starts, whose record is the review worker's.
    let jobs = RecordedBy {
        inner: &world.jobs,
        store: &world.store,
        by: Some("worker:review"),
        reviews: usize::MAX,
        started: Cell::new(0),
        trust_at_behaviour: Some(&world.store),
        once_trusted: false,
    };
    let report = world.conductor_over("lane-a", &jobs).run(ticket).unwrap();
    assert_eq!(report, done());
    let by = Some("worker:review".to_string());
    // The first review's record does not count: the same head is reviewed
    // again before the merge.
    assert_eq!(review_actors(&world, ticket), [None, by.clone(), by]);
    let reviews = world.job_kinds();
    let reviews = reviews.iter().filter(|kind| **kind == JobKind::Review);
    assert_eq!(reviews.count(), 2);
    assert_eq!(
        world.code_host.statuses(),
        [(sha("c1"), ReviewStatus::Approved)]
    );
}

/// D-63-1, item 3: a review started on a lane host before `trust-on`, found
/// unfinished by a pass after it, is stopped where it runs and ended, since
/// its result would not count. The review is sent again to the review
/// worker, which is marked as the one the worker was sent, and only that job
/// is.
#[test]
fn a_review_left_behind_from_before_trust_on_is_discarded_and_sent_to_the_review_worker() {
    let world = World::new();
    world.store.trust_reviews("admin").unwrap();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let run = world.store.start_run(ticket, "test-host").unwrap();
    let stale = world.store.new_job(run, ticket, JobKind::Review).unwrap();
    let spec = JobSpec {
        edit: false,
        models: None,
        command: None,
        quota: Default::default(),
        head: None,
        builds: None,
        token: None,
        ticket,
        ticket_kind: yard::store::TicketKind::Task,
        kind: JobKind::Review,
        worktree: world.worktree(ticket).path,
        brief: String::new(),
        revision: 1,
        findings: Vec::new(),
        authors: Vec::new(),
        family_preference: None,
        builder: None,
        tier: Tier::Normal,
        repair: None,
        check_log: None,
        conflict: None,
        merge_review: None,
        activation: None,
        docs: String::new(),
        not_harness: Vec::new(),
        lane: Default::default(),
        token_limit: None,
        slot: None,
        build_only: false,
        failed_first: Vec::new(),
        compare_base: false,
    };
    let handle = world.jobs.start(&stale.key, &spec).unwrap();
    world.store.set_job_handle(stale.id, &handle.0).unwrap();
    let jobs = RecordedBy {
        inner: &world.jobs,
        store: &world.store,
        by: Some("worker:review"),
        reviews: usize::MAX,
        started: Cell::new(0),
        trust_at_behaviour: None,
        once_trusted: false,
    };
    let report = world.conductor_over("lane-a", &jobs).run(ticket).unwrap();
    assert_eq!(report, done());

    assert_eq!(world.jobs.stopped(), std::slice::from_ref(&stale.key));
    let all = world.store.jobs(ticket).unwrap();
    let ended = all.iter().find(|job| job.id == stale.id).unwrap();
    assert_eq!(ended.state, Some(JobState::Failed));
    assert!(!world.store.job_to_review_worker(stale.id).unwrap());
    // It never had a receipt, so it got no token and its end counts nothing.
    assert_eq!(world.store.review_receipt(stale.id).unwrap(), None);
    let grant = world
        .store
        .review_grant("example/widgets", Some(&stale.key));
    assert!(grant.unwrap().is_err());
    let sent: Vec<_> = all
        .iter()
        .filter(|job| world.store.job_to_review_worker(job.id).unwrap())
        .map(|job| job.kind)
        .collect();
    assert!(sent == [JobKind::Review, JobKind::Behaviour], "{sent:?}");
    // Its records are the review worker's, and the head is approved.
    let by = Some("worker:review".to_string());
    assert!(
        review_actors(&world, ticket)
            .iter()
            .all(|actor| *actor == by)
    );
    assert_eq!(
        world.code_host.statuses(),
        [(sha("c1"), ReviewStatus::Approved)]
    );
}

/// A world whose store is a file, so a hold can open the same store on its
/// own thread, as `yard review trust-on` reaches `yardd`'s.
pub(super) fn world_on_file() -> (World, std::path::PathBuf) {
    let mut world = World::new();
    let path = world.passes.join("yard.db");
    std::fs::create_dir_all(&world.passes).unwrap();
    world.store = Store::open(&path, world.clock.clone()).unwrap();
    (world, path)
}

/// `yard review trust-on` from another opener of the store at `path`.
pub(super) fn trust_on_at(
    path: &std::path::Path,
    limit: Duration,
) -> Result<yard::store::Trust, String> {
    let store = Store::open(path, Arc::new(FakeClock::new(Timestamp(1_000)))).unwrap();
    yard::conductor::review_gate::trust_on(&store, &[], &|_| Ok(false), limit, "admin")
}

/// The review worker's runner over `world`, as `trust-on` leaves it.
pub(super) fn review_worker_runs(world: &World) -> RecordedBy<'_> {
    RecordedBy {
        inner: &world.jobs,
        store: &world.store,
        by: Some("worker:review"),
        reviews: usize::MAX,
        started: Cell::new(0),
        trust_at_behaviour: None,
        once_trusted: true,
    }
}

fn named(world: &World, ticket: TicketId, name: &str) -> Vec<serde_json::Value> {
    let events = world.store.events(ticket).unwrap();
    let named = events.into_iter().filter(|event| event.name == name);
    named.map(|event| event.payload).collect()
}

/// The amendment of 2026-12-06: a pass that read its events before
/// `trust-on` and reaches the post of `yard/review` after it does not post,
/// and writes `review.pass_fenced`. The pass is held between its read and
/// the post while `trust-on` runs.
#[test]
fn a_pass_that_read_before_trust_on_does_not_post_after_it() {
    use yard::conductor::review_gate::{Act, ReviewGate};
    let (world, path) = world_on_file();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let gate = ReviewGate::of(&world.store);
    let trusted = Arc::new(AtomicBool::new(false));
    let seen = trusted.clone();
    gate.hold_before_check(Some(Box::new(move |act| {
        if act == Act::Post && !seen.swap(true, Ordering::SeqCst) {
            trust_on_at(&path, Duration::from_secs(5)).unwrap();
        }
    })));
    let jobs = review_worker_runs(&world);
    let _ = world.conductor_over("lane-a", &jobs).run(ticket);
    gate.hold_before_check(None);
    assert!(
        trusted.load(Ordering::SeqCst),
        "the pass never reached the post"
    );
    assert_eq!(world.code_host.statuses(), []);
    assert!(!world.record(ticket).contains(&"merge.done".to_string()));
    let fenced = named(&world, ticket, "review.pass_fenced");
    assert_eq!(fenced.len(), 1, "{fenced:?}");
    assert_eq!(fenced[0]["about"], "post yard/review");
    assert_eq!(fenced[0]["read"], 0);
    assert_eq!(fenced[0]["now"], 1);
}

/// The amendment of 2026-12-06: a pass that read its events before
/// `trust-on` and reaches the merge after it does not merge, and writes
/// `review.pass_fenced`. Its head's `yard/review` was posted under the lower
/// counter, so the next pass does not merge it either: review and verify are
/// asked for again, and the head is posted again under the new counter
/// before it is merged.
#[test]
fn a_pass_that_read_before_trust_on_does_not_merge_after_it_and_the_head_is_reviewed_again() {
    use yard::conductor::review_gate::{Act, ReviewGate};
    let (world, path) = world_on_file();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let gate = ReviewGate::of(&world.store);
    let trusted = Arc::new(AtomicBool::new(false));
    let seen = trusted.clone();
    gate.hold_before_check(Some(Box::new(move |act| {
        if act == Act::Merge && !seen.swap(true, Ordering::SeqCst) {
            trust_on_at(&path, Duration::from_secs(5)).unwrap();
        }
    })));
    let jobs = review_worker_runs(&world);
    let _ = world.conductor_over("lane-a", &jobs).run(ticket);
    assert!(
        trusted.load(Ordering::SeqCst),
        "the pass never reached the merge"
    );
    // Posted under the counter it read; not merged after trust-on.
    assert_eq!(
        world.code_host.statuses(),
        [(sha("c1"), ReviewStatus::Approved)]
    );
    assert!(!world.record(ticket).contains(&"merge.done".to_string()));
    let fenced = named(&world, ticket, "review.pass_fenced");
    assert_eq!(fenced.len(), 1, "{fenced:?}");
    assert_eq!(fenced[0]["about"], "merge");
    let reviews_before = world.job_kinds().len();

    let report = world.conductor_over("lane-a", &jobs).run(ticket).unwrap();
    gate.hold_before_check(None);
    assert_eq!(report, done());
    let asked = named(&world, ticket, "review.asked_again");
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert_eq!(asked[0]["commit"], "c1");
    assert_eq!(asked[0]["epoch"], 1);
    // The records from before trust-on have no actor and do not count, so
    // the head is reviewed by the review worker; its `yard/review` is still
    // the one posted under the lower counter, so before the merge review
    // and the behaviour review are asked for again, and the head is posted
    // again under the new counter.
    let again = &world.job_kinds()[reviews_before..];
    let twice = [JobKind::Review, JobKind::Behaviour].repeat(2);
    assert_eq!(again, twice);
    let rows = world.store.events(ticket).unwrap();
    let at = |name: &str| rows.iter().rposition(|row| row.name == name).unwrap();
    assert!(at("review.asked_again") < at("review.done"));
    assert!(at("review.done") < at("merge.done"));
    assert_eq!(
        world.code_host.statuses(),
        [
            (sha("c1"), ReviewStatus::Approved),
            (sha("c1"), ReviewStatus::Approved)
        ]
    );
    assert!(world.record(ticket).contains(&"merge.done".to_string()));
}

/// Trust turned on where this process's gate does not see it, after the gate's
/// own read: the counter read in the transaction that records the post, or
/// the merge call, still stops it.
#[test]
fn trust_turned_on_past_the_gate_still_stops_the_post_and_the_merge() {
    use yard::conductor::review_gate::{Act, ReviewGate};
    for (stopped, about, posts) in [(Act::Post, "post yard/review", 0), (Act::Merge, "merge", 1)] {
        let (world, path) = world_on_file();
        let ticket = world.ticket(TicketKind::Task, &[]);
        let gate = ReviewGate::of(&world.store);
        let trusted = AtomicBool::new(false);
        gate.hold_after_check(Some(Box::new(move |act| {
            if act == stopped && !trusted.swap(true, Ordering::SeqCst) {
                let clock = Arc::new(FakeClock::new(Timestamp(1_000)));
                let other = Store::open(&path, clock).unwrap();
                other.trust_reviews("admin").unwrap();
            }
        })));
        let jobs = review_worker_runs(&world);
        let _ = world.conductor_over("lane-a", &jobs).run(ticket);
        gate.hold_after_check(None);
        assert_eq!(world.code_host.statuses().len(), posts, "{about}");
        assert!(!world.record(ticket).contains(&"merge.done".to_string()));
        let fenced = named(&world, ticket, "review.pass_fenced");
        assert_eq!(fenced.len(), 1, "{about}: {fenced:?}");
        assert_eq!(fenced[0]["about"], about);
        assert_eq!(fenced[0]["read"], 0);
        assert_eq!(fenced[0]["now"], 1);
    }
}

/// A head whose `yard/review` was posted with no counter recorded, and on
/// which no merge was refused, is not merged on that status: review and
/// verify are asked for again, and no merge is sent until the head is posted
/// again under the counter. The counter's record is lost between the post
/// and the merge.
#[test]
fn a_head_with_no_recorded_counter_is_reviewed_again_and_not_merged_on() {
    use yard::conductor::review_gate::{Act, ReviewGate};
    let (world, path) = world_on_file();
    world.store.trust_reviews("admin").unwrap();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let gate = ReviewGate::of(&world.store);
    let lost = Arc::new(AtomicBool::new(false));
    let seen = lost.clone();
    gate.hold_before_check(Some(Box::new(move |act| {
        if act == Act::Merge && !seen.swap(true, Ordering::SeqCst) {
            let raw = rusqlite::Connection::open(&path).unwrap();
            raw.execute("DELETE FROM review_posts", []).unwrap();
        }
    })));
    let jobs = review_worker_runs(&world);
    let _ = world.conductor_over("lane-a", &jobs).run(ticket);
    let _ = world.conductor_over("lane-a", &jobs).run(ticket);
    gate.hold_before_check(None);
    assert!(lost.load(Ordering::SeqCst));
    // No merge was refused on the head: only the missing counter says to ask.
    assert!(!world.record(ticket).contains(&"merge.refused".to_string()));
    let asked = named(&world, ticket, "review.asked_again");
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert_eq!(asked[0]["commit"], "c1");
    let kinds = world.job_kinds();
    let count = |want: JobKind| kinds.iter().filter(|kind| **kind == want).count();
    assert_eq!(count(JobKind::Review), 2, "{kinds:?}");
    assert_eq!(count(JobKind::Behaviour), 2, "{kinds:?}");
    // No verify job is ordered: the ticket has no finding to verify, so the
    // verify record is the one the asking again discards, with the review's.
    // The merge came only after the head was reviewed again and posted under
    // the counter: nothing merged on the unrecorded status.
    let rows = world.store.events(ticket).unwrap();
    let at = |name: &str| rows.iter().rposition(|row| row.name == name).unwrap();
    assert!(at("review.asked_again") < at("review.done"));
    assert!(at("review.done") < at("merge.done"));
    let first_ask = rows
        .iter()
        .position(|row| row.name == "review.asked_again")
        .unwrap();
    assert!(
        rows[first_ask..]
            .iter()
            .take_while(|row| row.name != "review.done")
            .all(|row| row.name != "merge.done"),
        "no merge sent before the head was reviewed again"
    );
    assert_eq!(world.code_host.statuses().len(), 2);
}

/// A repo where a red main holds no merge, whose newest main commit has not
/// finished its runs while the last finished run failed `ci` (t-2532).
fn unfinished_main_after_a_failed_run() -> World {
    let world = World::new();
    world.code_host.set_base(BaseCi::Pending);
    world.code_host.set_finished_main("m-red", &["ci"]);
    world
}

/// `job` of run `run` on `m-red` failed `test`.
fn fail_on_main(world: &World, run: i64, job: &str, test: &str) {
    let log = format!("test {test} ... FAILED");
    world
        .code_host
        .add_failed_log_in(&sha("m-red"), "app", run, job, &log);
}

/// [`drive`] in a repo with `red_main_holds_merges = false`.
fn drive_unholding(world: &World, ticket: TicketId) -> Outcome {
    let mut conductor = world.conductor("lane-a");
    conductor.repo_mut().red_main_holds_merges = false;
    drive_with(world, &conductor, ticket)
}

#[test]
fn an_unholding_repo_does_not_repeat_a_check_when_finished_logs_name_other_tests() {
    let world = unfinished_main_after_a_failed_run();
    let ticket = world.ticket(TicketKind::Task, &[]);
    fail_on_main(&world, 9, "ci", "widgets::other");
    for _ in 0..3 {
        world.jobs.script(
            JobKind::Check,
            JobState::Failed,
            local_failure(&["widgets::on_main"], &["widgets::on_main"]),
        );
    }

    let outcome = drive_unholding(&world, ticket);
    assert!(
        matches!(
            outcome,
            Outcome::Wait {
                on: Wait::MainRed(_),
                ..
            }
        ),
        "{outcome:?}; events: {:?}",
        world.record(ticket)
    );
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 1);

    // The same finished result and no known head: green releases the wait
    // once, but a second failure must not immediately re-enter the check.
    world.code_host.set_base(BaseCi::Green);
    let outcome = drive_unholding(&world, ticket);
    assert!(
        matches!(
            outcome,
            Outcome::Wait {
                on: Wait::MainRed(_),
                ..
            }
        ),
        "{outcome:?}; events: {:?}",
        world.record(ticket)
    );
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 2);
    assert!(matches!(
        drive_unholding(&world, ticket),
        Outcome::Wait {
            on: Wait::MainRed(_),
            ..
        }
    ));
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 2);
}

#[test]
fn an_unholding_repo_does_not_repeat_a_check_when_main_was_already_green() {
    let world = unfinished_main_after_a_failed_run();
    world.code_host.set_base(BaseCi::Green);
    fail_on_main(&world, 9, "ci", "widgets::other");
    let ticket = world.ticket(TicketKind::Task, &[]);
    for _ in 0..3 {
        world.jobs.script(
            JobKind::Check,
            JobState::Failed,
            local_failure(&["widgets::on_main"], &["widgets::on_main"]),
        );
    }
    let outcome = drive_unholding(&world, ticket);
    assert!(
        matches!(
            outcome,
            Outcome::Wait {
                on: Wait::MainRed(_),
                ..
            }
        ),
        "{outcome:?}; events: {:?}",
        world.record(ticket)
    );
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 1);
}

#[test]
fn an_unholding_repo_releases_an_unmatched_wait_when_main_gets_a_new_tip() {
    let world = unfinished_main_after_a_failed_run();
    world.code_host.set_main_red("m-head", &[]);
    world.code_host.set_base(BaseCi::Pending);
    fail_on_main(&world, 9, "ci", "widgets::other");
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.jobs.script(
        JobKind::Check,
        JobState::Failed,
        local_failure(&["widgets::on_main"], &["widgets::on_main"]),
    );
    assert!(matches!(
        drive_unholding(&world, ticket),
        Outcome::Wait {
            on: Wait::MainRed(_),
            ..
        }
    ));
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 1);

    world.code_host.set_main_red("m-new", &[]);
    world.code_host.set_base(BaseCi::Pending);
    assert_eq!(drive_unholding(&world, ticket), Outcome::Done);
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 2);
}

#[test]
fn an_unholding_repo_releases_an_unmatched_wait_after_a_new_finished_result() {
    let world = unfinished_main_after_a_failed_run();
    fail_on_main(&world, 9, "ci", "widgets::other");
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.jobs.script(
        JobKind::Check,
        JobState::Failed,
        local_failure(&["widgets::on_main"], &["widgets::on_main"]),
    );
    assert!(matches!(
        drive_unholding(&world, ticket),
        Outcome::Wait {
            on: Wait::MainRed(_),
            ..
        }
    ));
    world.code_host.set_finished_main("m-later", &["ci"]);
    world.code_host.add_failed_log_in(
        &sha("m-later"),
        "app",
        9,
        "ci",
        "test widgets::other ... FAILED",
    );
    assert_eq!(drive_unholding(&world, ticket), Outcome::Done);
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 2);
}

#[test]
fn an_unholding_repo_waits_on_the_last_finished_run_until_a_later_one_passes() {
    let world = unfinished_main_after_a_failed_run();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let output = local_failure(&["widgets::on_main"], &["widgets::on_main"]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);
    fail_on_main(&world, 9, "ci", "widgets::on_main");

    for _ in 0..2 {
        let outcome = drive_unholding(&world, ticket);
        assert!(waits_main_red(&outcome, "ci"), "{outcome:?}");
    }
    assert!(jobs_of(&world, JobKind::Fix).is_empty());

    // A later run passes that test but fails another, and another check
    // fails too, the head still unfinished: merged in and checked.
    world
        .code_host
        .set_finished_main("m-fixed", &["ci", "lint"]);
    let log = "test widgets::other ... FAILED";
    world
        .code_host
        .add_failed_log_in(&sha("m-fixed"), "app", 9, "ci", log);
    world.git.set_merge_main(MergeMain::Merged(sha("m1")));
    assert_eq!(drive_unholding(&world, ticket), Outcome::Done);
    let record = world.record(ticket);
    let waited = record.iter().position(|n| n == "check.main_red").unwrap();
    assert_eq!(record[waited + 1], "wait_ci.merged_main_before_rerun");
}

#[test]
fn an_unholding_repo_sends_a_failure_main_passes_to_a_fix_job_that_is_told_what_fails_on_main() {
    let world = unfinished_main_after_a_failed_run();
    fail_on_main(&world, 9, "ci", "widgets::on_main");
    // Another run's log on that commit is not the finished run's.
    fail_on_main(&world, 8, "ci", "widgets::old_run");
    let ticket = world.ticket(TicketKind::Task, &[]);
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![("The widget drops items.".to_string(), Cause::Implementation)],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    world
        .jobs
        .script(JobKind::Check, JobState::Succeeded, JobOutput::None);
    let output = local_failure(
        &["widgets::on_main", "widgets::mine"],
        &["widgets::on_main"],
    );
    world.jobs.script(JobKind::Check, JobState::Failed, output);
    world
        .jobs
        .script(JobKind::Fix, JobState::Succeeded, JobOutput::None);

    drive_unholding(&world, ticket);
    assert!(!world.record(ticket).contains(&"check.main_red".to_string()));
    let fixes = jobs_of(&world, JobKind::Fix);
    assert_eq!(fixes.len(), 2);
    let brief = &fixes[1].brief;
    assert!(brief.contains("m-red: ci fail"), "{brief}");
    let listed = "- `widgets::on_main`: no fix ticket yet\n";
    assert!(brief.contains(listed), "{brief}");
    assert!(!brief.contains("widgets::old_run"), "{brief}");

    // Once the newest finished run passes, no brief names the test.
    world.code_host.set_finished_main("m-fixed", &[]);
    let next = world.ticket(TicketKind::Task, &[]);
    drive_unholding(&world, next);
    let mut jobs = world.jobs.started();
    jobs.retain(|job| job.ticket == next);
    assert!(!jobs.is_empty());
    assert!(jobs.iter().all(|job| !job.brief.contains(listed)));
}
