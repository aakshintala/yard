use super::*;
use fix_ci::failed_after_rerun;
use job_retries::limited;

/// How one start of a build job goes.
#[derive(Clone, Copy)]
enum Start {
    Goes,
    /// Ends `blocked: other`, saying `.0`.
    Quits(&'static str),
    /// The same, leaving an uncommitted edit behind.
    QuitsDirty,
    /// Ends unfinished, advancing the branch when a head is given.
    Unfinished(&'static str, Option<&'static str>),
}

fn listed() -> (World, TicketId) {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    (world, ticket)
}

fn quit(world: &World, ticket: TicketId, said: &str) {
    let jobs = world.store.jobs(ticket).unwrap();
    let job = jobs.last().unwrap().id;
    let form = serde_json::json!({
        "blocked": {"kind": "other", "details": said},
        "summary": "could not finish",
    });
    world
        .store
        .insert_handoff(job, ticket, "build", "blocked", &form)
        .unwrap();
}

fn take(world: &World, list: &[(&str, &str)]) {
    let list = list.iter().map(|(m, f)| entry(m, f)).collect();
    world.jobs.use_list(JobKind::Build, Tier::Normal, list);
}

/// Run `ticket`, its builds taking `list` and going as `starts` says.
fn run(
    world: &World,
    ticket: TicketId,
    list: &[(&str, &str)],
    starts: &[Start],
) -> Result<Report, ConductorError> {
    take(world, list);
    let seen = Cell::new(0);
    let started = |kind| {
        if kind != JobKind::Build {
            return Ok(());
        }
        let at = seen.replace(seen.get() + 1);
        match starts.get(at).copied().unwrap_or(Start::Goes) {
            Start::Goes => {}
            Start::Quits(said) => quit(world, ticket, said),
            Start::Unfinished(said, head) => {
                let job = world.store.jobs(ticket).unwrap().last().unwrap().id;
                let form = serde_json::json!({"blocked": {"kind": "unfinished", "details": said}, "summary": "work remains"});
                world
                    .store
                    .insert_handoff(job, ticket, "build", "blocked", &form)
                    .unwrap();
                if let Some(head) = head {
                    world.git.set_head(sha(head));
                }
            }
            Start::QuitsDirty => {
                quit(world, ticket, "gave up");
                world.git.set_uncommitted(&["src/widget.rs"]);
            }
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

/// The models of the ticket's build-kind jobs, oldest first.
fn built_on(world: &World, ticket: TicketId) -> Vec<String> {
    let jobs = world.store.jobs(ticket).unwrap();
    jobs.into_iter()
        .filter(|job| job.kind == JobKind::Build)
        .filter_map(|job| job.model)
        .collect()
}

fn payloads(world: &World, ticket: TicketId, name: &str) -> Vec<serde_json::Value> {
    let events = world.store.events(ticket).unwrap();
    events
        .into_iter()
        .filter(|event| event.name == name)
        .map(|event| event.payload)
        .collect()
}

const LIST: &[(&str, &str)] = &[("a-1", "a"), ("b-1", "b")];

fn parked(report: Report) -> yard::conductor::ParkReport {
    let Outcome::Park(park) = report.outcome else {
        panic!("expected a park, not {:?}", report.outcome);
    };
    assert_eq!(park.reason, ParkReason::JobFailed, "{}", park.seen);
    park
}

#[test]
fn unfinished_commit_continues_when_starting_tree_cannot_be_read() {
    let (world, ticket) = listed();
    world.git.fail_next_wip_tree();
    assert_eq!(
        run(
            &world,
            ticket,
            LIST,
            &[Start::Unfinished("committed part", Some("new-head"))]
        )
        .unwrap(),
        done()
    );
    let retries = payloads(&world, ticket, "job.retried");
    assert_eq!(retries.len(), 1);
    assert_eq!(retries[0]["rule"], "unfinished");
    assert_eq!(built_on(&world, ticket).len(), 2);
}

#[test]
fn unfinished_check_repair_keeps_its_report_through_a_refused_retry() {
    let world = World::publish_first();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.jobs.script(
        JobKind::Check,
        JobState::Failed,
        local_failure(&["widgets::holds_three"], &[]),
    );
    let builds = Cell::new(0);
    let started = |kind| {
        if kind == JobKind::Build {
            let at = builds.replace(builds.get() + 1);
            if at == 1 {
                let job = world.store.jobs(ticket).unwrap().last().unwrap().id;
                let form = serde_json::json!({"blocked":{"kind":"unfinished","details":"finish the repair"},"summary":"work remains"});
                world
                    .store
                    .insert_handoff(job, ticket, "build", "blocked", &form)
                    .unwrap();
                world.git.set_head(sha("partial-repair"));
                job_retries::refused(&world, JobKind::Build);
            }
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
    assert_eq!(conductor.run(ticket).unwrap(), done());
    let jobs = jobs_of(&world, JobKind::Build);
    assert_eq!(jobs.len(), 4);
    assert!(jobs[2].brief.contains("finish the repair"));
    assert!(jobs[3].brief.contains("finish the repair"));
    assert!(jobs[2].repair.is_some() && jobs[3].repair.is_some());
    let record = world.record(ticket);
    assert!(
        !record.contains(&"worktree.moved".to_string()),
        "{record:?}"
    );
    assert!(record.contains(&"check.repaired".to_string()));
}

#[test]
fn unfinished_builds_continue_twice_then_park_with_all_reports() {
    let (world, ticket) = listed();
    let starts = [
        Start::Unfinished("first part", Some("h1")),
        Start::Unfinished("second part", Some("h2")),
        Start::Unfinished("third part", Some("h3")),
    ];
    let park = parked(run(&world, ticket, LIST, &starts).unwrap());
    let retries = payloads(&world, ticket, "job.retried");
    assert_eq!(retries.len(), 2, "{retries:?}");
    assert!(retries.iter().all(|retry| retry["rule"] == "unfinished"));
    for said in ["first part", "second part", "third part"] {
        assert!(park.seen.contains(said), "{}", park.seen);
    }
    let started = world.jobs.started();
    let builds: Vec<_> = started
        .iter()
        .filter(|spec| spec.kind == JobKind::Build)
        .collect();
    assert_eq!(builds.len(), 3);
    assert!(builds[1].brief.contains("first part"));
    assert!(builds[2].brief.contains("second part"));
    job_retries::unpark(&world, ticket);
    let resumed = [
        Start::Unfinished("fourth part", Some("h4")),
        Start::Unfinished("fifth part", Some("h5")),
        Start::Unfinished("sixth part", Some("h6")),
    ];
    let park = parked(run(&world, ticket, LIST, &resumed).unwrap());
    assert_eq!(payloads(&world, ticket, "job.retried").len(), 4);
    assert!(park.seen.contains("fourth part"));
    assert!(!park.seen.contains("first part"));
}

#[test]
fn unfinished_retry_survives_a_restart_before_the_next_job() {
    let (world, ticket) = listed();
    take(&world, LIST);
    let started = |kind| {
        if kind == JobKind::Build {
            let job = world.store.jobs(ticket).unwrap().last().unwrap().id;
            let form = serde_json::json!({"blocked":{"kind":"unfinished","details":"saved part one"},"summary":"work remains"});
            world
                .store
                .insert_handoff(job, ticket, "build", "blocked", &form)
                .unwrap();
            world.git.set_head(sha("part-one"));
            world
                .store
                .quota_depleted("p-a", Timestamp(10_000_000))
                .unwrap();
            world
                .store
                .quota_depleted("p-b", Timestamp(10_000_000))
                .unwrap();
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
    assert_eq!(payloads(&world, ticket, "job.retried").len(), 1);
    assert_eq!(built_on(&world, ticket).len(), 1);
    world.store.quota_depleted("p-a", Timestamp(0)).unwrap();
    world.store.quota_depleted("p-b", Timestamp(0)).unwrap();
    assert_eq!(world.run(ticket), done());
    assert_eq!(built_on(&world, ticket).len(), 2);
    assert_eq!(payloads(&world, ticket, "job.retried").len(), 1);
    let started = world.jobs.started();
    let builds: Vec<_> = started
        .iter()
        .filter(|spec| spec.kind == JobKind::Build)
        .collect();
    assert_eq!(builds.len(), 2);
    assert!(builds[1].brief.contains("saved part one"));
}

#[test]
fn unfinished_counts_saved_binary_edits_not_inherited_dirty_work() {
    for edited in [false, true] {
        let (world, ticket) = listed();
        let root = hermetic::temp_path(if edited {
            "unfinished-changed"
        } else {
            "unfinished-inherited"
        });
        let (git, worktree) = super::merge_follow_ups::real_worktree(&root, ticket);
        let file = worktree.path.join("data.bin");
        std::fs::write(&file, [0_u8, 1, 2]).unwrap();
        world.git.use_real_worktree(git, worktree);
        take(&world, LIST);
        let starts = Cell::new(0);
        let started = |kind| {
            if kind == JobKind::Build {
                let index = starts.replace(starts.get() + 1);
                if edited && index == 0 {
                    std::fs::write(&file, [0_u8, 3, 4]).unwrap();
                }
                let job = world.store.jobs(ticket).unwrap().last().unwrap().id;
                let form = serde_json::json!({"blocked":{"kind":"unfinished","details":"more work"},"summary":"work remains"});
                world
                    .store
                    .insert_handoff(job, ticket, "build", "blocked", &form)
                    .unwrap();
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
        parked(conductor.run(ticket).unwrap());
        assert_eq!(
            payloads(&world, ticket, "job.retried").len(),
            usize::from(edited)
        );
        assert_eq!(starts.get(), if edited { 2 } else { 1 });
        let _ = std::fs::remove_dir_all(root);
    }
}

#[test]
fn unfinished_without_a_branch_change_parks_at_once() {
    let (world, ticket) = listed();
    let park = parked(
        run(
            &world,
            ticket,
            LIST,
            &[Start::Unfinished("work remains", None)],
        )
        .unwrap(),
    );
    assert!(park.seen.contains("work remains"));
    assert!(payloads(&world, ticket, "job.retried").is_empty());
}

#[test]
fn a_build_that_quits_with_no_edit_moves_to_the_next_model() {
    let (world, ticket) = listed();
    let starts = [Start::Quits("not in this run")];
    assert_eq!(run(&world, ticket, LIST, &starts).unwrap(), done());

    assert_eq!(built_on(&world, ticket), ["a-1", "b-1"]);
    let moves = payloads(&world, ticket, "job.retried");
    assert_eq!(moves.len(), 1, "{moves:?}");
    assert_eq!(moves[0]["rule"], "gave_up");
    assert_eq!(moves[0]["model"], "a-1");
    assert_eq!(moves[0]["text"], "not in this run");
    assert_eq!(moves[0]["next"], "b-1");
    let picks = payloads(&world, ticket, "job.model_picked");
    let moved = picks.iter().find(|pick| pick["model"] == "b-1").unwrap();
    assert_eq!(
        (&moved["session"], &moved["why"]),
        (&"new".into(), &"gave_up".into())
    );
    // The model that quit wrote nothing, so a reviewer may be of its family.
    let started = world.jobs.started();
    let review = started.iter().find(|s| s.kind == JobKind::Review).unwrap();
    assert_eq!(review.authors, ["b"]);
}

/// Two entries of one model: the session the quitting job was prompted in
/// could be resumed by the next, and is not.
#[test]
fn the_next_entry_of_the_same_model_starts_a_fresh_session() {
    let (world, ticket) = listed();
    let effort = |effort: &str| yard::ports::job_runner::live::Model {
        effort: Some(effort.to_string()),
        ..entry("a-1", "a")
    };
    world.jobs.use_list(
        JobKind::Build,
        Tier::Normal,
        vec![effort("low"), effort("high")],
    );
    let builds = Cell::new(0);
    let started = |kind| {
        if kind == JobKind::Build && builds.replace(builds.get() + 1) == 0 {
            quit(&world, ticket, "gave up");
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
    assert_eq!(conductor.run(ticket).unwrap(), done());

    assert_eq!(built_on(&world, ticket), ["a-1:low", "a-1:high"]);
    let started = world.jobs.started();
    let builds: Vec<_> = started
        .iter()
        .filter(|s| s.kind == JobKind::Build)
        .collect();
    assert_eq!(builds[1].lane.resume, None);
    let picks = payloads(&world, ticket, "job.model_picked");
    let moved = picks
        .iter()
        .find(|pick| pick["model"] == "a-1:high")
        .unwrap();
    assert_eq!(
        (&moved["session"], &moved["why"]),
        (&"new".into(), &"gave_up".into())
    );
}

#[test]
fn an_earlier_commit_is_no_change_of_the_job_that_quits() {
    let (world, ticket) = listed();
    world.git.set_head(sha("h1"));
    let starts = [Start::Quits("not in this run")];
    assert_eq!(run(&world, ticket, LIST, &starts).unwrap(), done());
    assert_eq!(built_on(&world, ticket), ["a-1", "b-1"]);
}

#[test]
fn a_build_that_quits_with_an_uncommitted_edit_parks() {
    let (world, ticket) = listed();
    let starts = [Start::QuitsDirty];
    parked(run(&world, ticket, LIST, &starts).unwrap());
    assert_eq!(built_on(&world, ticket), ["a-1"]);
    assert_eq!(payloads(&world, ticket, "job.retried").len(), 0);
}

#[test]
fn a_build_started_on_a_dirty_worktree_parks() {
    let (world, ticket) = listed();
    world.git.set_uncommitted(&["src/widget.rs"]);
    let starts = [Start::Quits("gave up")];
    parked(run(&world, ticket, LIST, &starts).unwrap());
    assert_eq!(built_on(&world, ticket), ["a-1"]);
}

#[test]
fn a_second_build_that_quits_parks_and_names_both() {
    let (world, ticket) = listed();
    let starts = [Start::Quits("first words"), Start::Quits("second words")];
    let list = &[("a-1", "a"), ("b-1", "b"), ("c-1", "c")];
    let park = parked(run(&world, ticket, list, &starts).unwrap());

    assert_eq!(built_on(&world, ticket), ["a-1", "b-1"]);
    for said in ["first words", "second words", "a-1", "b-1"] {
        assert!(park.seen.contains(said), "{said}: {}", park.seen);
    }
    assert_eq!(payloads(&world, ticket, "job.retried").len(), 1);
}

#[test]
fn a_build_that_quits_with_no_other_model_parks() {
    let (world, ticket) = listed();
    let starts = [Start::Quits("gave up")];
    parked(run(&world, ticket, &[("a-1", "a")], &starts).unwrap());
    assert_eq!(built_on(&world, ticket), ["a-1"]);
}

#[test]
fn a_pinned_model_that_quits_parks() {
    let (world, ticket) = listed();
    let pin = serde_json::json!({"by": "switchyard", "step": "build", "model": "a-1"});
    world.store.append_event(ticket, "unparked", &pin).unwrap();
    let starts = [Start::Quits("gave up")];
    parked(run(&world, ticket, LIST, &starts).unwrap());
    assert_eq!(payloads(&world, ticket, "job.retried").len(), 0);
}

/// `yardd` dies after the move is recorded, while the next job runs.
#[test]
fn a_restart_after_the_move_still_moves_once() {
    let (world, ticket) = listed();
    let waits = Cell::new(false);
    let builds = Cell::new(0);
    take(&world, LIST);
    let started = |kind| {
        if kind == JobKind::Build {
            match builds.replace(builds.get() + 1) {
                0 => quit(&world, ticket, "gave up"),
                _ => waits.set(true),
            }
        }
        Ok(())
    };
    let wait = || match waits.replace(false) {
        true => Err(died()),
        false => Ok(()),
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &wait,
    };
    let conductor = Conductor {
        fresh: None,
        hosts: None,
        others: None,
        jobs: &jobs,
        ..world.conductor("lane-a")
    };
    conductor.run(ticket).unwrap_err();
    assert_eq!(world.run(ticket), done());
    assert_eq!(built_on(&world, ticket), ["a-1", "b-1"]);
    assert_eq!(payloads(&world, ticket, "job.retried").len(), 1);
}

/// The entry left is only out of quota: the ticket waits for it. The wait ends
/// the pass after the move is recorded and before the next job starts, so the
/// pass that takes it up picks from the record.
#[test]
fn a_move_to_an_entry_out_of_quota_waits_and_then_moves_once() {
    let (world, ticket) = listed();
    take(&world, LIST);
    let started = |kind| {
        if kind == JobKind::Build {
            quit(&world, ticket, "gave up");
            // Another ticket's job runs into the limit while this one runs.
            world
                .store
                .quota_depleted("p-b", Timestamp(10_000_000))
                .unwrap();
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
    assert_eq!(built_on(&world, ticket), ["a-1"]);
    let moves = payloads(&world, ticket, "job.retried");
    assert_eq!(moves.len(), 1, "{moves:?}");
    assert!(moves[0].get("next").is_none(), "{moves:?}");

    world.store.quota_depleted("p-b", Timestamp(0)).unwrap();
    assert_eq!(world.run(ticket), done());
    assert_eq!(built_on(&world, ticket), ["a-1", "b-1"]);
    assert_eq!(payloads(&world, ticket, "job.retried").len(), 1);
    let picks = payloads(&world, ticket, "job.model_picked");
    let moved = picks.iter().find(|pick| pick["model"] == "b-1").unwrap();
    assert_eq!(
        (&moved["session"], &moved["why"]),
        (&"new".into(), &"gave_up".into())
    );
}

/// The retry of a full context that quits moves on and is still that retry.
#[test]
fn a_context_retry_that_quits_keeps_its_reading_limits_on_the_next_model() {
    let (world, ticket) = listed();
    world
        .jobs
        .script_text(JobKind::Build, JobState::Failed, JobOutput::None, "");
    world.jobs.script_errors(
        JobKind::Build,
        "Autocompact is thrashing: the context refilled to the limit within 3 turns \
         of the previous compact, 3 times in a row.",
    );
    let starts = [Start::Goes, Start::Quits("gave up")];
    assert_eq!(run(&world, ticket, LIST, &starts).unwrap(), done());
    assert_eq!(built_on(&world, ticket), ["a-1", "a-1", "b-1"]);
    assert_eq!(limited(&world, JobKind::Build), [false, true, true]);
    let picks = payloads(&world, ticket, "job.model_picked");
    let moved = picks.iter().find(|pick| pick["model"] == "b-1").unwrap();
    assert_eq!(moved["why"], "context");
}

#[test]
fn unfinished_fix_continues_and_keeps_its_reports() {
    let world = World::new();
    let ticket = failed_after_rerun(&world);
    let list = || LIST.iter().map(|(m, f)| entry(m, f)).collect();
    world.jobs.use_list(JobKind::Fix, Tier::Normal, list());
    let count = Cell::new(0);
    let started = |kind| {
        if kind == JobKind::Fix {
            let at = count.replace(count.get() + 1);
            let job = world.store.jobs(ticket).unwrap().last().unwrap().id;
            let form = serde_json::json!({"blocked":{"kind":"unfinished","details":format!("fix part {at}")},"summary":"work remains"});
            world
                .store
                .insert_handoff(job, ticket, "fix", "blocked", &form)
                .unwrap();
            world.git.set_head(sha(&format!("fix-head-{at}")));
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
    let park = parked(conductor.run(ticket).unwrap());
    for said in ["fix part 0", "fix part 1", "fix part 2"] {
        assert!(park.seen.contains(said), "{}", park.seen);
    }
    assert_eq!(
        payloads(&world, ticket, "job.retried")
            .iter()
            .filter(|row| row["rule"] == "unfinished")
            .count(),
        2
    );
    assert_eq!(count.get(), 3);
}

/// Only a build moves: a fix job that ends the same way parks, though its
/// list has another entry.
#[test]
fn a_fix_job_that_quits_with_no_edit_parks() {
    let world = World::new();
    let ticket = failed_after_rerun(&world);
    let list = || LIST.iter().map(|(m, f)| entry(m, f)).collect();
    world.jobs.use_list(JobKind::Fix, Tier::Normal, list());
    world.jobs.use_list(JobKind::Build, Tier::Normal, list());
    world
        .jobs
        .script(JobKind::Fix, JobState::Failed, JobOutput::None);
    let started = |kind| {
        if kind == JobKind::Fix {
            let jobs = world.store.jobs(ticket).unwrap();
            let job = jobs.last().unwrap().id;
            let form = serde_json::json!({
                "blocked": {"kind": "other", "details": "gave up"},
                "summary": "could not finish",
            });
            world
                .store
                .insert_handoff(job, ticket, "fix", "blocked", &form)
                .unwrap();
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
    parked(conductor.run(ticket).unwrap());
    assert_eq!(payloads(&world, ticket, "job.retried").len(), 0);
    let jobs = world.store.jobs(ticket).unwrap();
    assert_eq!(jobs.iter().filter(|j| j.kind == JobKind::Fix).count(), 1);
    assert_eq!(payloads(&world, ticket, "fix_ci.blocked").len(), 1);
}
