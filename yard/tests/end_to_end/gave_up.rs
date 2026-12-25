use super::*;

/// How one start of a build job goes.
#[derive(Clone, Copy)]
enum Start {
    Goes,
    /// Ends `blocked: other`, saying `.0`.
    Quits(&'static str),
    /// The same, leaving an uncommitted edit behind.
    QuitsDirty,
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
    // The model that quit wrote nothing, so a reviewer may be of its family.
    let started = world.jobs.started();
    let review = started.iter().find(|s| s.kind == JobKind::Review).unwrap();
    assert_eq!(review.authors, ["b"]);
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
