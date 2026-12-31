use super::*;

/// t-530: a build the conductor ran in a node named `make` records that
/// name, so the pipeline unchanged has no node gone, and the node renamed
/// (its brief kept), or named back `build`, is gone for the ticket.
#[test]
fn a_build_result_names_the_node_that_ran_and_a_rename_makes_it_gone() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);

    assert_eq!(
        drive_on(&world, ticket, build_named("make"), &|_| {}),
        Outcome::Done
    );

    let events = world.store.events(ticket).unwrap();
    let built = events.iter().find(|e| e.name == "build.done").unwrap();
    assert_eq!(built.payload["node"], "make");
    // The node is written when the job is sent, for a restart to read.
    assert_eq!(
        world
            .store
            .job_producer(JobId(built.payload["job"].as_i64().unwrap()))
            .unwrap()
            .as_deref(),
        Some("make")
    );
    assert_eq!(gone_at_build(&world, ticket, &build_named("make")), None);
    for renamed in ["build", "forge"] {
        assert_eq!(
            gone_at_build(&world, ticket, &build_named(renamed)).as_deref(),
            Some("make"),
            "{renamed}"
        );
    }
}

/// t-530: a build job that ended with no `build.done`, taken after a restart
/// on a config that renamed its node, is of the node it was sent for.
#[test]
fn a_recovered_build_keeps_the_node_it_was_sent_for_when_the_config_renamed_it() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    for event in [
        Event::Claimed {
            holder: "lane-a".to_string(),
            worktree: world.worktree(ticket),
        },
        Event::QuestionsAsked {
            job: JobId(1),
            questions: Vec::new(),
            description: Default::default(),
            warning: None,
            node: None,
        },
    ] {
        append(&world, ticket, &event);
    }
    // The original build had recorded its starting head before its job.
    world
        .store
        .append_event(
            ticket,
            "build.baseline",
            &serde_json::json!({"head": "base"}),
        )
        .unwrap();
    let run = world.store.start_run(ticket, "test-host").unwrap();
    let asked = world
        .store
        .new_job(run, ticket, JobKind::Questions)
        .unwrap();
    let left = world.store.new_job(run, ticket, JobKind::Build).unwrap();
    for job in [asked.id, left.id] {
        world
            .store
            .finish_job(job, JobState::Succeeded, &empty_report(&world), None)
            .unwrap();
    }
    // The job was sent for `make`; the config the daemon restarts on names
    // that node `forge`.
    world.store.set_job_producer(left.id, "make").unwrap();
    world.git.set_head(sha("B"));
    world.git.leave_unchanged();
    let mut conductor = world.conductor("lane-a");
    use_pipelines(&mut conductor, build_named("forge"));

    conductor.run(ticket).unwrap();

    assert!(jobs_of(&world, JobKind::Build).is_empty());
    let events = world.store.events(ticket).unwrap();
    let built = events.iter().find(|e| e.name == "build.done").unwrap();
    assert_eq!(built.payload["job"], left.id.0);
    assert_eq!(built.payload["node"], "make");
    assert_eq!(
        gone_at_build(&world, ticket, &build_named("forge")).as_deref(),
        Some("make")
    );
}

/// t-530: a build job still running when the daemon stopped, found again on
/// a config that renamed its node, is reattached to, and its result is of the
/// node it was sent for, not the one the config now names.
#[test]
fn a_build_reattached_to_after_a_rename_keeps_the_node_it_was_sent_for() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    for event in [
        Event::Claimed {
            holder: "lane-a".to_string(),
            worktree: world.worktree(ticket),
        },
        Event::QuestionsAsked {
            job: JobId(1),
            questions: Vec::new(),
            description: Default::default(),
            warning: None,
            node: None,
        },
    ] {
        append(&world, ticket, &event);
    }
    // The original build had recorded its starting head before its job.
    world
        .store
        .append_event(
            ticket,
            "build.baseline",
            &serde_json::json!({"head": "base"}),
        )
        .unwrap();
    let run = world.store.start_run(ticket, "test-host").unwrap();
    let asked = world
        .store
        .new_job(run, ticket, JobKind::Questions)
        .unwrap();
    world
        .store
        .finish_job(asked.id, JobState::Succeeded, &empty_report(&world), None)
        .unwrap();
    // The build job was sent for `make` and had not ended.
    let left = world.store.new_job(run, ticket, JobKind::Build).unwrap();
    world.store.set_job_producer(left.id, "make").unwrap();
    world.git.set_head(sha("B"));
    world.git.leave_unchanged();
    // The daemon restarts on a config that names the node `forge`.
    let mut conductor = world.conductor("lane-a");
    use_pipelines(&mut conductor, build_named("forge"));

    conductor.run(ticket).unwrap();

    let events = world.store.events(ticket).unwrap();
    let built = events.iter().find(|e| e.name == "build.done").unwrap();
    assert_eq!(built.payload["job"], left.id.0);
    assert_eq!(built.payload["node"], "make");
    assert_eq!(
        world.store.job_producer(left.id).unwrap().as_deref(),
        Some("make")
    );
    assert_eq!(
        gone_at_build(&world, ticket, &build_named("forge")).as_deref(),
        Some("make")
    );
}

/// Drive `ticket` on `pipelines`, with receipts on as [`drive_receipts`]
/// has them, and `at_start` called as each job starts.
pub(super) fn drive_on(
    world: &World,
    ticket: TicketId,
    pipelines: yard::conductor::pipeline_load::RepoPipelines,
    at_start: &dyn Fn(JobKind),
) -> Outcome {
    world.git.track_changes();
    world.jobs.use_check_command(Some(&CHECK));
    let started = |kind| {
        if matches!(kind, JobKind::Build | JobKind::Fix) {
            world.git.touch();
        }
        at_start(kind);
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &|| Ok(()),
    };
    let mut conductor = Conductor {
        jobs: &jobs,
        ..world.conductor("lane-a")
    };
    use_pipelines(&mut conductor, pipelines);
    drive_with(world, &conductor, ticket)
}

/// The record's node events and repairs, oldest first.
fn nodes_done(world: &World, ticket: TicketId) -> Vec<String> {
    world
        .record(ticket)
        .into_iter()
        .filter(|name| {
            name.starts_with("command.")
                || name.starts_with("check.")
                || name == "build.done"
                || name == "fix.done"
        })
        .collect()
}

/// pipeline.md, P7: a formatter's check as a `command` node before the
/// check runs on the build's head; its failure sends the build back to
/// repair it, as a failed check does, and the repaired head runs it again
/// before the check.
#[test]
fn a_refused_command_stops_without_retry_or_repair() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let line = "scripts/check: FAIL (exit 75): not started: no room";
    world.jobs.script_text(
        JobKind::Check,
        JobState::Failed,
        check_ended("exit 75"),
        &format!("{line}\ncp: failed\n"),
    );
    let Outcome::Park(report) = drive_on(&world, ticket, format_pipelines(false), &|_| {}) else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::Environment);
    assert!(report.seen.contains(line), "{}", report.seen);
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 1);
    assert_eq!(jobs_of(&world, JobKind::Fix).len(), 0);
    assert_eq!(
        world
            .record(ticket)
            .iter()
            .filter(|event| *event == "check.lost")
            .count(),
        1
    );
}

#[test]
fn command_slot_timeouts_wait_without_lost_checks() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .store
        .set_caps(
            "test-host",
            yard::store::Caps {
                lanes: 4,
                builds: 1,
            },
        )
        .unwrap();
    for count in 1..=3 {
        world
            .jobs
            .script(JobKind::Check, JobState::Failed, check_ended("exit 75"));
        let outcome = drive_on(&world, ticket, format_pipelines(false), &|kind| {
            if kind == JobKind::Check {
                let job = world.store.jobs(ticket).unwrap().pop().unwrap();
                world
                    .store
                    .record_slot_wait(ticket, &job.key, "full")
                    .unwrap();
            }
        });
        assert!(
            matches!(
                outcome,
                Outcome::Wait {
                    step: Step::Command,
                    on: Wait::BuildSlot(_),
                    ..
                }
            ),
            "{outcome:?}"
        );
        assert_eq!(world.store.slot_wait(ticket).unwrap().unwrap().count, count);
        assert!(
            !world
                .record(ticket)
                .iter()
                .any(|name| name == "check.lost" || name == "parked")
        );
    }
    assert_eq!(
        drive_on(&world, ticket, format_pipelines(false), &|_| {}),
        Outcome::Done
    );
}

#[test]
fn a_formatter_s_check_before_the_check_runs_and_loops_to_a_repair_on_fail() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .jobs
        .script(JobKind::Check, JobState::Failed, check_ended("exit 1"));

    assert_eq!(
        drive_on(&world, ticket, format_pipelines(false), &|_| {}),
        Outcome::Done
    );

    assert_eq!(
        nodes_done(&world, ticket),
        [
            "build.done",
            "command.failed",
            "check.repaired",
            "command.done",
            "check.done"
        ]
    );
    let checks = jobs_of(&world, JobKind::Check);
    let runs: Vec<Option<String>> = checks
        .iter()
        .map(|spec| spec.command.as_ref().map(|command| command.run.clone()))
        .collect();
    assert_eq!(
        runs,
        [
            Some("cargo fmt --check".to_string()),
            Some("cargo fmt --check".to_string()),
            None
        ]
    );
    // The build is sent back to repair it: one repair, of the build.
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 2);
    let failed = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .find(|event| event.name == "command.failed")
        .unwrap();
    assert_eq!(failed.payload["node"], "format");
    assert_eq!(failed.payload["outcome"], "fail");
}

/// A formatter that rewrites a file, though it exits 0, is `fail`, naming
/// the file: a command must leave the worktree as it found it.
#[test]
fn a_formatter_that_rewrites_a_file_is_fail() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let checks = Cell::new(0);
    let at_start = |kind| {
        if kind == JobKind::Check {
            checks.set(checks.get() + 1);
            if checks.get() == 1 {
                world.git.touch();
                world.git.set_uncommitted(&["src/lib.rs"]);
            }
        }
    };

    assert_eq!(
        drive_on(&world, ticket, format_pipelines(false), &at_start),
        Outcome::Done
    );

    let failed = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .find(|event| event.name == "command.failed")
        .expect("a command.failed");
    assert_eq!(failed.payload["files"], serde_json::json!(["src/lib.rs"]));
    assert_eq!(
        nodes_done(&world, ticket),
        [
            "build.done",
            "command.failed",
            "check.repaired",
            "command.done",
            "check.done"
        ]
    );
}

/// Drive a fresh ticket on the format pipeline with `edit` applied to its
/// text; the names of the nodes its reviews were recorded against.
fn review_nodes_run(edit: &dyn Fn(String) -> String) -> (Outcome, Vec<String>, World) {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let text = edit(FORMAT_PIPELINE.replace("RECEIPT", "receipt = false"));
    let pipelines = yard::conductor::pipeline_load::RepoPipelines {
        loaded: yard::conductor::pipeline_load::load(&text).unwrap(),
        setting: Some(yard::conductor::pipeline_load::PipelineSetting::One(
            "fmt".to_string(),
        )),
    };
    let outcome = drive_on(&world, ticket, pipelines, &|_| {});
    let nodes = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .filter(|event| event.name == "review.done")
        .map(|event| event.payload["node"].as_str().unwrap_or("").to_string())
        .collect();
    (outcome, nodes, world)
}

/// A pipeline with only a behaviour review runs that review, and records it
/// against its node: no code review runs first.
#[test]
fn a_pipeline_with_only_a_behaviour_review_runs_only_that() {
    let (outcome, nodes, world) = review_nodes_run(&|text| {
        let cut = text.find("[pipeline.fmt.code_review]").unwrap();
        let end = text.find("[pipeline.fmt.behaviour_review]").unwrap();
        format!("{}{}", &text[..cut], &text[end..])
            .replace("pass = \"code_review\"", "pass = \"behaviour_review\"")
    });
    assert_eq!(outcome, Outcome::Done);
    assert_eq!(nodes, ["behaviour_review"]);
    assert!(jobs_of(&world, JobKind::Review).is_empty());
}

/// Two `review` nodes of one kind are each read, each recorded against its
/// own node, and the ticket reaches the merge.
#[test]
fn two_reviews_of_one_kind_are_each_read_against_their_own_node() {
    let (outcome, nodes, _) = review_nodes_run(&|text| {
        text.replace(
            "[pipeline.fmt.behaviour_review]\ntype = \"review\"\nkind = \"behaviour\"",
            "[pipeline.fmt.behaviour_review]\ntype = \"review\"\nkind = \"code\"",
        )
    });
    assert_eq!(outcome, Outcome::Done);
    assert_eq!(nodes, ["code_review", "behaviour_review"]);
}

/// The review nodes run in the order the graph reaches them, not the order
/// the pipeline declares them: a behaviour review that comes first by its
/// edges runs first, though the code review is declared first.
#[test]
fn reviews_run_in_the_order_of_the_graph_not_of_the_declaration() {
    let (outcome, nodes, _) = review_nodes_run(&|text| {
        text.replace(
            "approved = \"merge\"\nfindings = \"fix\"",
            "approved = \"code_review\"\nfindings = \"fix\"",
        )
        .replace(
            "approved = \"behaviour_review\"\nfindings = \"behaviour_review\"",
            "approved = \"merge\"\nfindings = \"fix\"",
        )
        .replace("pass = \"code_review\"", "pass = \"behaviour_review\"")
    });
    assert_eq!(outcome, Outcome::Done);
    assert_eq!(nodes, ["behaviour_review", "code_review"]);
}

/// The check repair's node names a configured form: its job ends against
/// that form, not the shipped repair form.
#[test]
fn a_check_repair_ends_with_its_node_s_configured_form() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .jobs
        .script(JobKind::Check, JobState::Failed, check_ended("exit 1"));
    let text = FORMAT_PIPELINE
        .replace("RECEIPT", "receipt = false")
        .replace(
            "brief = \"repair\"\n",
            "brief = \"repair\"\nform = \"fixit\"\n",
        )
        + "\n[forms.fixit.note]\nrequired = true\nreaders = [\"pr\"]\n";
    let pipelines = yard::conductor::pipeline_load::RepoPipelines {
        loaded: yard::conductor::pipeline_load::load(&text).unwrap(),
        setting: Some(yard::conductor::pipeline_load::PipelineSetting::One(
            "fmt".to_string(),
        )),
    };

    assert_eq!(drive_on(&world, ticket, pipelines, &|_| {}), Outcome::Done);

    let builds: Vec<_> = world
        .store
        .jobs(ticket)
        .unwrap()
        .into_iter()
        .filter(|job| job.kind == JobKind::Build)
        .collect();
    assert_eq!(builds.len(), 2);
    assert_eq!(world.store.job_node(builds[0].id).unwrap(), None);
    assert_eq!(
        world.store.job_node(builds[1].id).unwrap().as_deref(),
        Some("form:fixit")
    );
}

/// A `limit` on a `command` node bounds the cycle it is in: once its command
/// has failed as often as the limit allows, the ticket parks with the
/// limit's reason instead of running it again.
#[test]
fn a_command_node_s_own_limit_parks_the_ticket() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    for _ in 0..6 {
        world
            .jobs
            .script(JobKind::Check, JobState::Failed, check_ended("exit 1"));
    }
    let text = FORMAT_PIPELINE.replace(
        "RECEIPT",
        "receipt = false\nlimit = { park = 2, reason = \"job_failed\" }",
    );
    let pipelines = yard::conductor::pipeline_load::RepoPipelines {
        loaded: yard::conductor::pipeline_load::load(&text).unwrap(),
        setting: Some(yard::conductor::pipeline_load::PipelineSetting::One(
            "fmt".to_string(),
        )),
    };

    let outcome = drive_on(&world, ticket, pipelines, &|_| {});

    assert!(matches!(outcome, Outcome::Park(_)), "{outcome:?}");
    let failed = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .filter(|event| event.name == "command.failed")
        .count();
    assert_eq!(failed, 1);
}

/// A file already uncommitted before the command, rewritten by it, is a
/// change too: the paths dirty before and after are the same, the content
/// is not.
#[test]
fn a_formatter_that_rewrites_an_already_dirty_file_is_fail() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let checks = Cell::new(0);
    let at_start = |kind| {
        if kind == JobKind::Build && checks.get() == 0 {
            world.git.touch();
            world.git.set_uncommitted(&["src/lib.rs"]);
            world
                .git
                .set_worktree_diff("diff --git a/src/lib.rs b/src/lib.rs\n+one");
        }
        if kind == JobKind::Check {
            checks.set(checks.get() + 1);
            if checks.get() == 1 {
                world
                    .git
                    .set_worktree_diff("diff --git a/src/lib.rs b/src/lib.rs\n+two");
            }
        }
    };

    drive_on(&world, ticket, format_pipelines(false), &at_start);

    let names = nodes_done(&world, ticket);
    assert_eq!(names[..2], ["build.done", "command.failed"], "{names:?}");
    let failed = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .find(|event| event.name == "command.failed")
        .unwrap();
    assert_eq!(failed.payload["files"], serde_json::json!(["src/lib.rs"]));
}

/// The binary half of the case above (t-661): git prints no content for a
/// binary file, only `Binary files ... differ`, so the change shows in the
/// diff's index line, whose hashes move. The failure names the file.
#[test]
fn a_command_that_rewrites_an_already_dirty_binary_file_names_it() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let checks = Cell::new(0);
    let binary = |index: &str| {
        format!(
            "diff --git a/img.png b/img.png\nindex {index} 100644\n\
             Binary files a/img.png and b/img.png differ"
        )
    };
    let at_start = |kind| {
        if kind == JobKind::Build && checks.get() == 0 {
            world.git.touch();
            world.git.set_uncommitted(&["img.png"]);
            world.git.set_worktree_diff(&binary("1111111..2222222"));
        }
        if kind == JobKind::Check {
            checks.set(checks.get() + 1);
            if checks.get() == 1 {
                world.git.set_worktree_diff(&binary("1111111..3333333"));
            }
        }
    };

    drive_on(&world, ticket, format_pipelines(false), &at_start);

    let names = nodes_done(&world, ticket);
    assert_eq!(names[..2], ["build.done", "command.failed"], "{names:?}");
    let failed = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .find(|event| event.name == "command.failed")
        .unwrap();
    assert_eq!(failed.payload["files"], serde_json::json!(["img.png"]));
}

/// A `command` node without `receipt = true` runs again on a tree it has
/// passed: a fix whose commit holds the build's files runs the formatter
/// again, and so does the check, keyed on the head commit. With `receipt = true` the
/// formatter takes its receipt too.
#[test]
fn a_command_without_a_receipt_runs_again_on_a_tree_it_has_passed() {
    for (receipt, runs) in [(false, 2), (true, 1)] {
        let world = World::new();
        let ticket = world.ticket(TicketKind::Task, &[]);
        one_finding(&world);
        // The fix's commit holds the build's files.
        world.git.set_tree("c2", "tree-c1");
        assert_eq!(
            drive_on(&world, ticket, format_pipelines(receipt), &|_| {}),
            Outcome::Done
        );
        let formats = jobs_of(&world, JobKind::Check)
            .into_iter()
            .filter(|spec| spec.command.is_some())
            .count();
        assert_eq!(formats, runs, "receipt = {receipt}");
        let done: Vec<serde_json::Value> = world
            .store
            .events(ticket)
            .unwrap()
            .into_iter()
            .filter(|event| event.name == "command.done")
            .map(|event| event.payload)
            .collect();
        assert_eq!(done.len(), 2, "receipt = {receipt}");
        assert_eq!(done[1]["commit"], "c2");
        assert_eq!(done[1].get("receipt").is_some(), receipt, "{}", done[1]);
        // The check keys on the head's commit: it ran again either way.
        assert!(checks_done(&world, ticket)[1].get("receipt").is_none());
    }
}

/// The t-166 case: a ticket parked `surveyor` on a held finding whose text
/// starts `UNDECIDED:`. A bare unpark parks it again at once, the finding
/// still open. An unpark with a ruling closes the finding as `yard settle`
/// does, so the next pass runs no fix round, does not park on it again,
/// and merges (t-263).
#[test]
fn an_unpark_with_a_ruling_closes_the_undecided_finding_it_rules_on() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![(
            "UNDECIDED: does the widget warn on a fourth item?".to_string(),
            Cause::Implementation,
        )],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    let held = JobOutput::Verify {
        quotes: quoted(&[FindingId(1)]),
        titles: Default::default(),
        reading: None,
        open: vec![FindingId(1)],
        blocks_main: Vec::new(),
        new: Vec::new(),
        surveyor: vec![FindingId(1)],
        preexisting: Vec::new(),
        causes: Vec::new(),
        elsewhere: Vec::new(),
        failed: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Verify, JobState::Succeeded, held);
    let parked = |world: &World| -> Vec<String> {
        world
            .store
            .events(ticket)
            .unwrap()
            .into_iter()
            .filter(|row| row.name == "parked")
            .map(|row| row.payload["reason"].as_str().unwrap().to_string())
            .collect()
    };

    let Outcome::Park(report) = drive(&world, ticket) else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::Surveyor);

    // A bare unpark changes nothing: the next pass parks on it again.
    world.store.unpark(ticket, "flywheel", || Ok(())).unwrap();
    assert!(matches!(drive(&world, ticket), Outcome::Park(_)));
    assert_eq!(parked(&world), ["surveyor", "surveyor"]);
    assert_eq!(world.store.open_findings(ticket).unwrap().len(), 1);

    let decision = world
        .store
        .unpark_with_ruling(
            ticket,
            yard::store::DecisionKind::Role,
            "flywheel",
            "The widget warns; the doc line stands.",
            None,
            None,
            false,
            None,
            || Ok(()),
        )
        .unwrap();
    assert_eq!(world.store.open_findings(ticket).unwrap(), Vec::new());
    let rows = world.store.events(ticket).unwrap();
    let tail = &rows[rows.len() - 2..];
    assert_eq!(tail[0].name, "findings.settled");
    assert_eq!(
        tail[0].payload,
        serde_json::json!({
            "findings": [1],
            "by": "flywheel",
            "cause": "disputed",
            "ruling": "The widget warns; the doc line stands."
        })
    );
    assert_eq!(tail[1].name, "unparked");
    assert_eq!(tail[1].payload["ruling"], decision.name());
    assert_eq!(tail[1].payload.get("findings"), None);

    assert_eq!(drive(&world, ticket), Outcome::Done);
    assert_eq!(parked(&world), ["surveyor", "surveyor"]);
    let kinds = world.job_kinds();
    assert_eq!(kinds.iter().filter(|k| **k == JobKind::Fix).count(), 1);
}

/// A conductor whose repo names `crates/loop/src/reviewer` for a second
/// review by `surveyor`, and `scripts/check` as a file a required check
/// runs (move.md, "A second review for named paths").
pub(super) fn second_review_conductor(world: &World) -> Conductor<'_> {
    let mut conductor = world.conductor("lane-a");
    conductor.repo_mut().second_review = Some(yard::config::SecondReview {
        paths: vec!["crates/loop/src/reviewer".to_string()],
        check_paths: vec!["scripts/check".to_string()],
        role: "surveyor".to_string(),
    });
    conductor
}

/// A world whose build runs on family `a` and whose reviews take `reviews`.
pub(super) fn second_review_world(reviews: &[(&str, &str)]) -> World {
    let world = World::new();
    world
        .jobs
        .use_list(JobKind::Build, Tier::Normal, vec![entry("a-1", "a")]);
    let reviews = reviews
        .iter()
        .map(|(model, family)| entry(model, family))
        .collect();
    world.jobs.use_list(JobKind::Review, Tier::Normal, reviews);
    world
}

/// The models of the ticket's review jobs, oldest first.
fn review_models(world: &World, ticket: TicketId) -> Vec<String> {
    let jobs = world.store.jobs(ticket).unwrap();
    jobs.into_iter()
        .filter(|job| job.kind == JobKind::Review)
        .filter_map(|job| job.model)
        .collect()
}

/// The ticket's pushed head, as its newest `push.done` names it.
pub(super) fn pushed_head(world: &World, ticket: TicketId) -> String {
    let events = world.store.events(ticket).unwrap();
    let pushed = events.iter().rev().find(|e| e.name == "push.done").unwrap();
    pushed.payload["commit"].as_str().unwrap().to_string()
}

pub(super) fn approve(world: &World, ticket: TicketId, role: &str, head: &str) {
    append(
        world,
        ticket,
        &Event::SecondReviewApproved {
            role: role.to_string(),
            head: CommitSha(head.to_string()),
        },
    );
}

/// A diff that touches a named path waits at merge for a review by a family
/// neither the build (`a`) nor the first review (`b`) used, and merges once
/// that review ends with no finding.
#[test]
fn a_named_path_merges_after_a_third_family_reviews_it() {
    let world = second_review_world(&[("b-1", "b"), ("c-1", "c")]);
    world
        .git
        .set_changed_paths(&["crates/loop/src/reviewer/mod.rs", "README.md"]);
    let ticket = world.ticket(TicketKind::Task, &[]);

    assert_eq!(
        drive_with(&world, &second_review_conductor(&world), ticket),
        Outcome::Done
    );

    assert_eq!(review_models(&world, ticket), ["b-1", "c-1"]);
    let started = world.jobs.started();
    let second = started
        .iter()
        .filter(|spec| spec.kind == JobKind::Review)
        .nth(1)
        .unwrap();
    assert_eq!(second.authors, ["a", "b"]);
    assert!(second.brief.contains("crates/loop/src/reviewer/mod.rs"));
    let events = world.store.events(ticket).unwrap();
    let due = events
        .iter()
        .find(|e| e.name == "second_review.due")
        .unwrap();
    assert_eq!(
        due.payload,
        serde_json::json!({
            "head": pushed_head(&world, ticket),
            "paths": ["crates/loop/src/reviewer/mod.rs"],
            "role": "surveyor",
        })
    );
    let nodes: Vec<_> = events
        .iter()
        .filter(|e| e.name == "review.done")
        .map(|e| e.payload["node"].clone())
        .collect();
    assert!(
        nodes.contains(&serde_json::json!("second_review")),
        "{nodes:?}"
    );
    assert!(world.record(ticket).contains(&"merge.done".to_string()));
}

/// The second review's findings go through the usual fix round, and its
/// own verify judges the fix. That verify never resumes the second reviewer,
/// though the model, the harness and the fix would allow it (t-1086).
#[test]
fn a_second_review_s_finding_is_fixed_and_verified_before_the_merge() {
    let world = second_review_world(&[("b-1", "b"), ("c-1", "c")]);
    world.jobs.resumable();
    world
        .jobs
        .use_list(JobKind::Verify, Tier::Normal, vec![entry("c-1", "c")]);
    world
        .git
        .set_changed_paths(&["crates/loop/src/reviewer/mod.rs"]);
    // The first review approves; the second finds one thing.
    world.jobs.script(
        JobKind::Review,
        JobState::Succeeded,
        JobOutput::Review {
            findings: vec![],
            blocks_main: vec![],
            notes: Vec::new(),
        },
    );
    world.jobs.script(
        JobKind::Review,
        JobState::Succeeded,
        JobOutput::Review {
            findings: vec![(
                "The reviewer drops a finding it cannot parse.".to_string(),
                Cause::Implementation,
            )],
            blocks_main: vec![],
            notes: Vec::new(),
        },
    );
    let ticket = world.ticket(TicketKind::Task, &[]);

    assert_eq!(
        drive_with(&world, &second_review_conductor(&world), ticket),
        Outcome::Done
    );

    let kinds = world.job_kinds();
    assert_eq!(kinds.iter().filter(|k| **k == JobKind::Fix).count(), 1);
    assert_eq!(kinds.iter().filter(|k| **k == JobKind::Verify).count(), 1);
    let events = world.store.events(ticket).unwrap();
    let verify = events.iter().find(|e| e.name == "verify.done").unwrap();
    assert_eq!(verify.payload["node"], "second_review");
    let verify_job = verify.payload["job"].as_i64().unwrap();
    let picked = events
        .iter()
        .find(|e| e.name == "job.model_picked" && e.payload["job"] == verify_job)
        .unwrap();
    assert_eq!(picked.payload["session"], "fresh");
    assert_eq!(picked.payload["why"], "second_review");
    assert!(
        world
            .jobs
            .resumed_specs()
            .iter()
            .all(|spec| spec.kind != JobKind::Verify)
    );
    assert!(world.record(ticket).contains(&"merge.done".to_string()));
}

/// With no third family on the review list, the merge waits with cause
/// `second_review`, saying so, until `role` approves the head being merged.
/// A test file under a named prefix is a match too.
#[test]
fn a_named_path_with_no_third_family_merges_on_the_role_s_approval() {
    let world = second_review_world(&[("b-1", "b")]);
    world
        .git
        .set_changed_paths(&["crates/loop/src/reviewer/tests/parse.rs"]);
    let ticket = world.ticket(TicketKind::Task, &[]);
    let conductor = second_review_conductor(&world);

    let outcome = drive_with(&world, &conductor, ticket);
    let Outcome::Wait {
        on: Wait::SecondReview(why),
        ..
    } = &outcome
    else {
        panic!("{outcome:?}");
    };
    assert!(why.contains("no third model family"), "{why}");
    assert!(why.contains("surveyor's approval"), "{why}");
    assert!(!world.record(ticket).contains(&"parked".to_string()));

    // An approval of another head, or by another role, does not count.
    let head = pushed_head(&world, ticket);
    approve(&world, ticket, "surveyor", "0ld");
    approve(&world, ticket, "flywheel", &head);
    assert!(matches!(
        drive_with(&world, &conductor, ticket),
        Outcome::Wait {
            on: Wait::SecondReview(_),
            ..
        }
    ));

    approve(&world, ticket, "surveyor", &head);
    assert_eq!(drive_with(&world, &conductor, ticket), Outcome::Done);
    assert_eq!(review_models(&world, ticket), ["b-1"]);
}

/// A diff that touches no named path merges as it does today.
#[test]
fn a_diff_touching_no_named_path_merges_with_no_second_review() {
    let world = second_review_world(&[("b-1", "b"), ("c-1", "c")]);
    world
        .git
        .set_changed_paths(&["crates/loop/src/reviewers.rs", "README.md"]);
    let ticket = world.ticket(TicketKind::Task, &[]);

    assert_eq!(
        drive_with(&world, &second_review_conductor(&world), ticket),
        Outcome::Done
    );

    assert_eq!(review_models(&world, ticket), ["b-1"]);
    assert!(
        !world
            .record(ticket)
            .contains(&"second_review.due".to_string())
    );
}

/// A diff that changes what a required check does waits for `role`'s
/// approval, whatever the paths: no review stands in for it.
#[test]
fn a_change_to_a_required_check_waits_for_the_role_s_approval() {
    let world = second_review_world(&[("b-1", "b"), ("c-1", "c")]);
    world.git.set_changed_paths(&["scripts/check"]);
    let ticket = world.ticket(TicketKind::Task, &[]);
    let conductor = second_review_conductor(&world);

    let outcome = drive_with(&world, &conductor, ticket);
    let Outcome::Wait {
        on: Wait::SecondReview(why),
        ..
    } = &outcome
    else {
        panic!("{outcome:?}");
    };
    assert!(why.contains("required check"), "{why}");
    assert_eq!(review_models(&world, ticket), ["b-1"]);

    approve(&world, ticket, "surveyor", &pushed_head(&world, ticket));
    assert_eq!(drive_with(&world, &conductor, ticket), Outcome::Done);
}

/// Admin passes every role check (identities.md, section 1): its approval of
/// the head lets a check change merge though the repo names `surveyor`.
#[test]
fn an_admin_approval_lets_a_required_check_change_merge() {
    let world = second_review_world(&[("b-1", "b"), ("c-1", "c")]);
    world.git.set_changed_paths(&["scripts/check"]);
    let ticket = world.ticket(TicketKind::Task, &[]);
    let conductor = second_review_conductor(&world);
    assert!(matches!(
        drive_with(&world, &conductor, ticket),
        Outcome::Wait {
            on: Wait::SecondReview(_),
            ..
        }
    ));
    let head = pushed_head(&world, ticket);
    approve(&world, ticket, "flywheel", &head);
    assert!(matches!(
        drive_with(&world, &conductor, ticket),
        Outcome::Wait {
            on: Wait::SecondReview(_),
            ..
        }
    ));
    approve(&world, ticket, "admin", &head);
    assert_eq!(drive_with(&world, &conductor, ticket), Outcome::Done);
}

/// An approval by a role the repo no longer names does not stop the review:
/// after `role` changes, a head approved by the old role is reviewed by a
/// third family when one is configured.
#[test]
fn an_approval_by_a_role_the_repo_dropped_does_not_stop_the_second_review() {
    let world = second_review_world(&[("b-1", "b")]);
    world
        .git
        .set_changed_paths(&["crates/loop/src/reviewer/mod.rs"]);
    let ticket = world.ticket(TicketKind::Task, &[]);
    let surveyor = second_review_conductor(&world);
    assert!(matches!(
        drive_with(&world, &surveyor, ticket),
        Outcome::Wait {
            on: Wait::SecondReview(_),
            ..
        }
    ));
    approve(&world, ticket, "surveyor", &pushed_head(&world, ticket));

    // The repo now names flywheel, and a third family is configured.
    world.jobs.use_list(
        JobKind::Review,
        Tier::Normal,
        vec![entry("b-1", "b"), entry("c-1", "c")],
    );
    let mut flywheel = second_review_conductor(&world);
    flywheel.repo_mut().second_review.as_mut().unwrap().role = "flywheel".to_string();
    assert_eq!(drive_with(&world, &flywheel, ticket), Outcome::Done);

    assert_eq!(review_models(&world, ticket), ["b-1", "c-1"]);
}

/// A first review that failed on family `b` and was done by `c` still rules
/// `b` out of the second review.
#[test]
fn a_failed_first_review_attempt_s_family_is_left_out_of_the_second_review() {
    let world = second_review_world(&[("b-1", "b"), ("c-1", "c")]);
    world
        .git
        .set_changed_paths(&["crates/loop/src/reviewer/mod.rs"]);
    world
        .jobs
        .script(JobKind::Review, JobState::Failed, JobOutput::None);
    let ticket = world.ticket(TicketKind::Task, &[]);
    let conductor = second_review_conductor(&world);
    assert!(matches!(
        drive_with(&world, &conductor, ticket),
        Outcome::Park(_)
    ));

    // The retry can only run on `c`; the second review then has no family
    // left, and waits.
    world
        .jobs
        .use_list(JobKind::Review, Tier::Normal, vec![entry("c-1", "c")]);
    unpark(&world, ticket);
    assert!(matches!(
        drive_with(&world, &conductor, ticket),
        Outcome::Wait {
            on: Wait::SecondReview(_),
            ..
        }
    ));
    // `b` is available again, but its failed first review attempt rules it
    // out.
    world.jobs.use_list(
        JobKind::Review,
        Tier::Normal,
        vec![entry("b-1", "b"), entry("c-1", "c")],
    );
    let outcome = drive_with(&world, &conductor, ticket);
    let models = review_models(&world, ticket);
    assert_eq!(models, ["b-1", "c-1"], "{models:?}");
    let Outcome::Wait {
        on: Wait::SecondReview(why),
        ..
    } = &outcome
    else {
        panic!("{outcome:?}");
    };
    assert!(why.contains("no third model family"), "{why}");
}

/// A fix run on the second reviewer's own family takes that review's
/// standing away: the merge waits for `role`.
#[test]
fn a_fix_on_the_second_reviewer_s_family_voids_that_review() {
    let world = second_review_world(&[("b-1", "b"), ("c-1", "c")]);
    world
        .jobs
        .use_list(JobKind::Fix, Tier::Normal, vec![entry("c-2", "c")]);
    world
        .jobs
        .use_list(JobKind::Verify, Tier::Normal, vec![entry("b-2", "b")]);
    world
        .git
        .set_changed_paths(&["crates/loop/src/reviewer/mod.rs"]);
    world.jobs.script(
        JobKind::Review,
        JobState::Succeeded,
        JobOutput::Review {
            findings: vec![],
            blocks_main: vec![],
            notes: Vec::new(),
        },
    );
    world.jobs.script(
        JobKind::Review,
        JobState::Succeeded,
        JobOutput::Review {
            findings: vec![(
                "The reviewer drops a finding it cannot parse.".to_string(),
                Cause::Implementation,
            )],
            blocks_main: vec![],
            notes: Vec::new(),
        },
    );
    let ticket = world.ticket(TicketKind::Task, &[]);
    let conductor = second_review_conductor(&world);

    let outcome = drive_with(&world, &conductor, ticket);
    let Outcome::Wait {
        on: Wait::SecondReview(why),
        ..
    } = &outcome
    else {
        panic!("{outcome:?}");
    };
    assert!(why.contains("also wrote a fix"), "{why}");
    assert!(!world.record(ticket).contains(&"merge.done".to_string()));

    approve(&world, ticket, "surveyor", &pushed_head(&world, ticket));
    assert_eq!(drive_with(&world, &conductor, ticket), Outcome::Done);
}

/// t-565: a merge call that errors after GitHub took it is read back before
/// the merge lock is released: the PR reads as merged, so the merge is
/// recorded and the lock is not let go with the outcome unknown.
#[test]
fn a_merge_call_that_errors_but_merged_is_recorded_before_the_lock_is_released() {
    let (world, _) = file_world("merge-timeout-readback");
    let ticket = world.ticket(TicketKind::Task, &[]);
    let repo = repo_of(&world, ticket);
    world.code_host.die_after_next_merge();

    let _ = drive_with(&world, &merge_checked(&world), ticket);

    let record = world.record(ticket);
    assert!(record.contains(&"merge.done".to_string()), "{record:?}");
    assert_eq!(world.store.merge_lock_holder(&repo).unwrap(), None);
}

/// t-565: before each PR read, whether `repo`'s merge lock is held live by
/// `ticket`, read through the database file: one entry per read.
fn lock_at_reads(world: &World, repo: &str, ticket: TicketId) -> Arc<Mutex<Vec<bool>>> {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (db, clock, repo) = (
        world.passes.join("yard.db"),
        world.clock.clone(),
        repo.to_string(),
    );
    let (db, log) = (rusqlite::Connection::open(db).unwrap(), seen.clone());
    let db = Mutex::new(db);
    world.code_host.on_read(move || {
        let held: Option<(i64, i64)> = db
            .lock()
            .unwrap()
            .query_row(
                "SELECT ticket_id, expires_at FROM merge_locks WHERE repo = ?1",
                [&repo],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .ok();
        let live = held.is_some_and(|(id, ends)| id == ticket.0 && ends > clock.now().0);
        log.lock().unwrap().push(live);
    });
    seen
}

/// t-565 (D-565-1): a read-back that answers on its third try goes on, the
/// lock held and live through the 5s and 10s waits, and the merge recorded.
#[test]
fn a_merge_read_back_that_answers_on_the_third_try_records_the_merge() {
    let (world, _) = file_world("merge-readback-third");
    let ticket = world.ticket(TicketKind::Task, &[]);
    let repo = repo_of(&world, ticket);
    world.code_host.time_out_next_merge(PrState::Merged, 2);
    let seen = lock_at_reads(&world, &repo, ticket);
    let start = world.clock.now();

    assert_eq!(
        drive_with(&world, &merge_checked(&world), ticket),
        Outcome::Done
    );

    let record = world.record(ticket);
    assert!(record.contains(&"merge.done".to_string()), "{record:?}");
    assert!(!record.contains(&"parked".to_string()), "{record:?}");
    assert_eq!(world.code_host.squashes().len(), 1);
    assert!(world.clock.now().0 - start.0 >= 15_000);
    let seen = seen.lock().unwrap().clone();
    assert!(seen.ends_with(&[true, true, true]), "{seen:?}");
    assert_eq!(world.store.merge_lock_holder(&repo).unwrap(), None);
}

/// t-565 (D-565-1): a read-back that never answers keeps the lock, renewed,
/// for 10 minutes, then parks `job_failed` at the merge step and only then
/// lets it go. The ticket's next pass reads the PR before anything else and
/// makes no merge call until GitHub answers; then it records the merge.
#[test]
fn a_merge_read_back_that_never_answers_parks_and_then_reads_first() {
    let (world, _) = file_world("merge-readback-never");
    let ticket = world.ticket(TicketKind::Task, &[]);
    let repo = repo_of(&world, ticket);
    world
        .code_host
        .time_out_next_merge(PrState::Merged, u32::MAX);
    let seen = lock_at_reads(&world, &repo, ticket);
    let start = world.clock.now();

    let outcome = drive_with(&world, &merge_checked(&world), ticket);

    let Outcome::Park(report) = outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!(
        (report.step, report.reason),
        (Step::Merge, ParkReason::JobFailed)
    );
    assert!(
        report.seen.contains("merge state unknown"),
        "{}",
        report.seen
    );
    assert!(world.clock.now().0 - start.0 >= 600_000);
    // Reads at 0s, 5s, 15s, 35s and nine 60s on: 13, all locked; none at 600s.
    let at_reads = seen.lock().unwrap().clone();
    assert!(
        at_reads.len() >= 13 && at_reads.ends_with(&[true; 13]),
        "{at_reads:?}"
    );
    assert_eq!(world.store.merge_lock_holder(&repo).unwrap(), None);
    assert!(!world.record(ticket).contains(&"merge.done".to_string()));

    unpark(&world, ticket);
    let reads = world.code_host.pr_reads();
    assert!(merge_checked(&world).run(ticket).is_err());
    assert_eq!(world.code_host.pr_reads(), reads + 1);
    assert_eq!(world.code_host.squashes().len(), 1);

    world.code_host.fail_next_reads(0);
    assert_eq!(
        drive_with(&world, &merge_checked(&world), ticket),
        Outcome::Done
    );
    assert!(world.record(ticket).contains(&"merge.done".to_string()));
    assert_eq!(world.code_host.squashes().len(), 1);
}

/// t-565: log, in the database, what the ticket's record holds the moment
/// its merge lock row is deleted: `(merge.done count, parked count)`.
fn log_lock_release(world: &World, ticket: TicketId) -> rusqlite::Connection {
    let db = rusqlite::Connection::open(world.passes.join("yard.db")).unwrap();
    db.execute_batch(&format!(
        "CREATE TABLE release_log (done INTEGER, parked INTEGER);
         CREATE TRIGGER release_seen AFTER DELETE ON merge_locks BEGIN
           INSERT INTO release_log VALUES (
             (SELECT COUNT(*) FROM events WHERE ticket_id = {id} AND name = 'merge.done'),
             (SELECT COUNT(*) FROM events WHERE ticket_id = {id} AND name = 'parked'));
         END;",
        id = ticket.0
    ))
    .unwrap();
    db
}

/// t-565: a second ticket asks for the repo's merge lock before every PR
/// read; each answer (who holds it) is logged.
fn second_asks_at_reads(
    world: &World,
    repo: &str,
    second: TicketId,
) -> Arc<Mutex<Vec<Option<TicketId>>>> {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let store = Store::open(&world.passes.join("yard.db"), world.clock.clone()).unwrap();
    let (repo, log) = (repo.to_string(), seen.clone());
    world.code_host.on_read(move || {
        // Reads before the merge step find the lock free: not asked then.
        if store.merge_lock_holder(&repo).unwrap().is_none() {
            return;
        }
        let held = store
            .take_merge_lock(&repo, second, "lane-b", MERGE_LOCK)
            .unwrap();
        log.lock().unwrap().push(held);
    });
    seen
}

/// t-565: the lock is let go only after the merge is recorded, and a second
/// ticket asking at each read finds it held by the first, never free.
#[test]
fn a_second_ticket_cannot_merge_before_a_timed_out_merge_is_recorded() {
    let (world, _) = file_world("merge-readback-second");
    let first = world.ticket(TicketKind::Task, &[]);
    let second = world.ticket(TicketKind::Task, &[]);
    let repo = repo_of(&world, first);
    let log = log_lock_release(&world, first);
    world.code_host.time_out_next_merge(PrState::Merged, 2);
    let asked = second_asks_at_reads(&world, &repo, second);

    assert_eq!(
        drive_with(&world, &merge_checked(&world), first),
        Outcome::Done
    );

    let asked = asked.lock().unwrap().clone();
    assert!(
        asked.len() >= 3 && asked.iter().all(|by| *by == Some(first)),
        "{asked:?}"
    );
    let (done, parked): (i64, i64) = log
        .query_row("SELECT done, parked FROM release_log", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert_eq!((done, parked), (1, 0));
}

/// t-565: with no answer for the bound, the park is recorded before the lock
/// is released, and the second ticket was held off through the whole wait.
#[test]
fn an_unknown_merge_outcome_is_parked_before_the_lock_is_released() {
    let (world, _) = file_world("merge-readback-second-never");
    let first = world.ticket(TicketKind::Task, &[]);
    let second = world.ticket(TicketKind::Task, &[]);
    let repo = repo_of(&world, first);
    let log = log_lock_release(&world, first);
    world
        .code_host
        .time_out_next_merge(PrState::Merged, u32::MAX);
    let asked = second_asks_at_reads(&world, &repo, second);

    let outcome = drive_with(&world, &merge_checked(&world), first);
    assert!(matches!(outcome, Outcome::Park(_)), "{outcome:?}");

    let asked = asked.lock().unwrap().clone();
    assert!(
        asked.len() >= 13 && asked.iter().all(|by| *by == Some(first)),
        "{asked:?}"
    );
    let (done, parked): (i64, i64) = log
        .query_row("SELECT done, parked FROM release_log", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert_eq!((done, parked), (0, 1));
}

/// t-565 (D-565-2): the ten minutes are wall time from the first read, reads
/// included. Each read takes 30s on the clock; each is given what is left,
/// the last is cut to it, and the park is made by the bound.
#[test]
fn slow_read_backs_are_cut_to_the_time_left_and_park_by_ten_minutes() {
    let (world, _) = file_world("merge-readback-slow");
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .code_host
        .time_out_next_merge(PrState::Merged, u32::MAX);
    world
        .code_host
        .reads_take(world.clock.clone(), Duration::from_secs(30));
    let starts = Arc::new(Mutex::new(Vec::new()));
    let (at, clock) = (starts.clone(), world.clock.clone());
    let reader = Store::open(&world.passes.join("yard.db"), world.clock.clone()).unwrap();
    let repo = repo_of(&world, ticket);
    world.code_host.on_read(move || {
        if reader.merge_lock_holder(&repo).unwrap().is_some() {
            at.lock().unwrap().push(clock.now().0);
        }
    });

    let outcome = drive_with(&world, &merge_checked(&world), ticket);

    assert!(matches!(outcome, Outcome::Park(_)), "{outcome:?}");
    let began = starts.lock().unwrap()[0];
    let took = world.clock.now().0 - began;
    assert!(took <= 600_000, "parked after {took}ms");
    let limits = world.code_host.read_limits();
    assert!(limits.iter().all(|left| *left <= Duration::from_secs(600)));
    assert!(
        limits.last().unwrap() < &Duration::from_secs(30),
        "{limits:?}"
    );
}

/// t-565 (D-565-2): a park that cannot be written is tried again, and when
/// it still fails the pass errors with the merge lock still held: it stays
/// held, renewed, past its lease, so a second ticket cannot take it.
#[test]
fn an_unrecorded_unknown_merge_outcome_does_not_release_the_lock() {
    let (world, _) = file_world("merge-readback-park-fails");
    let ticket = world.ticket(TicketKind::Task, &[]);
    let second = world.ticket(TicketKind::Task, &[]);
    let repo = repo_of(&world, ticket);
    world
        .code_host
        .time_out_next_merge(PrState::Merged, u32::MAX);
    let db = rusqlite::Connection::open(world.passes.join("yard.db")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER no_park BEFORE INSERT ON events WHEN NEW.name = 'parked'
         BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
    )
    .unwrap();

    assert!(merge_checked(&world).run(ticket).is_err());
    assert!(!world.record(ticket).contains(&"parked".to_string()));

    // Hours past the lease, the lock is still the first ticket's.
    world.clock.advance(Duration::from_secs(3 * 3600));
    assert_eq!(
        world
            .store
            .take_merge_lock(&repo, second, "lane-b", MERGE_LOCK)
            .unwrap(),
        Some(ticket)
    );
}

/// t-565: a merge call that errors with the PR still open releases the lock
/// and ends the pass as a wait; the next pass merges. One closed meanwhile
/// parks `pr_closed`, the lock released (D-565-1).
#[test]
fn a_merge_read_back_that_finds_the_pr_open_or_closed_lets_the_lock_go() {
    let (world, _) = file_world("merge-readback-open");
    let ticket = world.ticket(TicketKind::Task, &[]);
    let repo = repo_of(&world, ticket);
    world.code_host.time_out_next_merge(PrState::Open, 0);
    let outcome = merge_checked(&world).run(ticket).unwrap().outcome;
    assert!(
        matches!(
            outcome,
            Outcome::Wait {
                step: Step::Merge,
                on: Wait::RateLimited(_)
            }
        ),
        "{outcome:?}"
    );
    assert_eq!(world.store.merge_lock_holder(&repo).unwrap(), None);
    assert!(!world.record(ticket).contains(&"merge.done".to_string()));
    assert_eq!(
        drive_with(&world, &merge_checked(&world), ticket),
        Outcome::Done
    );

    let (world, _) = file_world("merge-readback-closed");
    let ticket = world.ticket(TicketKind::Task, &[]);
    let repo = repo_of(&world, ticket);
    world.code_host.time_out_next_merge(PrState::Closed, 0);
    let outcome = drive_with(&world, &merge_checked(&world), ticket);
    let Outcome::Park(report) = outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!(
        (report.step, report.reason),
        (Step::Merge, ParkReason::PrClosed)
    );
    assert_eq!(world.store.merge_lock_holder(&repo).unwrap(), None);
}

/// pipeline.md section 4: a configured job node's `models` list reaches the
/// pick, and its `session = "fresh"` governs the session, though the
/// default pipeline's build node says otherwise.
#[test]
fn a_configured_job_node_s_models_and_session_govern_its_pick() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .jobs
        .use_list(JobKind::Build, Tier::Normal, vec![entry("a-medium", "a")]);
    let text = FORMAT_PIPELINE
        .replace("RECEIPT", "receipt = false")
        .replace(
            "brief = \"build\"\ndone = \"format\"",
            "brief = \"build\"\nmodels = \"diagnose\"\nsession = \"fresh\"\ndone = \"format\"",
        );
    let pipelines = yard::conductor::pipeline_load::RepoPipelines {
        loaded: yard::conductor::pipeline_load::load(&text).unwrap(),
        setting: Some(yard::conductor::pipeline_load::PipelineSetting::One(
            "fmt".to_string(),
        )),
    };
    assert_eq!(drive_on(&world, ticket, pipelines, &|_| {}), Outcome::Done);
    assert!(
        world
            .jobs
            .pick_models()
            .contains(&(JobKind::Build, Some(JobKind::Diagnose))),
        "{:?}",
        world.jobs.pick_models()
    );
    let picked = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .find(|event| event.name == "job.model_picked")
        .unwrap();
    assert_eq!(picked.payload["session"], "fresh");
}

/// A job node named other than its brief, with `session = "continue"`, runs
/// in the lane's session (the first is new, not fresh); and a `command`
/// node's job is given no head, so the runner keeps it in the lane's
/// worktree, the tree whose change the conductor reads.
#[test]
fn a_renamed_continue_node_keeps_its_session_and_a_command_runs_in_the_lane() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .jobs
        .use_list(JobKind::Build, Tier::Normal, vec![entry("a-medium", "a")]);
    let text = FORMAT_PIPELINE
        .replace("RECEIPT", "receipt = false")
        .replace("[pipeline.fmt.build]", "[pipeline.fmt.implement]")
        .replace(
            "brief = \"build\"\ndone",
            "brief = \"build\"\nsession = \"continue\"\ndone",
        );
    let text = text.replace("done = \"build\"", "done = \"implement\"");
    let pipelines = yard::conductor::pipeline_load::RepoPipelines {
        loaded: yard::conductor::pipeline_load::load(&text).unwrap(),
        setting: Some(yard::conductor::pipeline_load::PipelineSetting::One(
            "fmt".to_string(),
        )),
    };
    assert_eq!(drive_on(&world, ticket, pipelines, &|_| {}), Outcome::Done);
    let picked = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .find(|event| event.name == "job.model_picked")
        .unwrap();
    assert_eq!(picked.payload["session"], "new");
    let commands: Vec<_> = jobs_of(&world, JobKind::Check)
        .into_iter()
        .filter(|spec| spec.command.is_some())
        .collect();
    assert!(!commands.is_empty());
    assert!(commands.iter().all(|spec| spec.head.is_none()));
}

/// t-711: the check of a head made by a merge of main at the CI wait fails
/// and parks; an unpark with a ruling and no `--recheck` starts a fix job
/// carrying the ruling, and the check runs only after it.
#[test]
fn a_ruling_on_a_failed_check_after_the_ci_wait_merged_main_starts_a_fix_with_the_ruling() {
    let world = World::new();
    let ticket = no_checks_at_the_pushed_head(&world);
    conflict_on(&world, "c1");
    world.clock.advance(Duration::from_secs(60 * 60));
    world.git.set_merge_main(MergeMain::Merged(sha("m1")));
    // The merged tree's check fails on a test the base passes.
    let output = local_failure(&["widgets::holds_three"], &[]);
    world.jobs.script(JobKind::Check, JobState::Failed, output);
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::JobFailed);
    assert!(
        world
            .record(ticket)
            .contains(&"wait_ci.merged_main".to_string())
    );

    let before = world.jobs.started().len();
    unpark_ruling(&world, ticket, "raise that entry");
    world.run(ticket);

    // The first job after the unpark is the fix; a check follows it.
    let after: Vec<JobKind> = world.jobs.started()[before..]
        .iter()
        .map(|spec| spec.kind)
        .collect();
    assert_eq!(after.first(), Some(&JobKind::Fix), "{after:?}");
    assert!(after[1..].contains(&JobKind::Check), "{after:?}");
    let fixes = jobs_of(&world, JobKind::Fix);
    assert_eq!(fixes.len(), 1, "{:?}", world.record(ticket));
    assert!(
        fixes[0].brief.contains("raise that entry"),
        "{}",
        fixes[0].brief
    );
}
