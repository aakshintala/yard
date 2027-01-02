use super::*;

#[test]
fn passes_launch_up_to_the_lane_cap_and_waits_run_again_later() {
    // The host may run three; a role lowers it to two first.
    let mut world = World::with("cap", |text| text.replace("lanes = 2", "lanes = 3"));
    world.ask(&["caps", "--host", "lane-host", "--lanes", "2"]);
    world.pending_ci();
    let [a, b, c] = ["a", "b", "c"].map(|title| world.ticket(title, TicketKind::Task));

    assert_eq!(world.tick(), [a, b]);
    // Both wait on CI and keep their claims, so they hold both lanes.
    assert_eq!(world.store.held_by("run@lane-host").unwrap(), [a, b]);
    assert_eq!(world.tick(), []);

    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [a, b]);

    // A role raises the cap back; the third starts.
    let raised = world.ask(&["caps", "--host", "lane-host", "--lanes", "3"]);
    assert_eq!(raised.text, "lane-host: lanes 3, builds 1, jobs 3");
    assert_eq!(world.tick(), [c]);
}

/// Identities ticket 17: a cap over an in-process host's configured
/// `lanes` and `builds` is kept as asked but never takes effect above them.
#[test]
fn a_cap_over_an_in_process_hosts_config_takes_effect_at_the_config() {
    let mut world = World::new("cap-bound");
    world.pending_ci();
    let [a, b, _c] = ["a", "b", "c"].map(|title| world.ticket(title, TicketKind::Task));

    let raised = world.ask(&[
        "caps",
        "--host",
        "lane-host",
        "--lanes",
        "9",
        "--builds",
        "7",
    ]);

    assert_eq!(
        raised.text,
        "lane-host: lanes 9, builds 7, jobs 2; in effect lanes 2, builds 1, jobs 2: the host's ceiling"
    );
    assert_eq!(
        world.store.caps("lane-host").unwrap(),
        Some(Caps {
            lanes: 9,
            builds: 7
        })
    );
    assert_eq!(world.tick(), [a, b]);
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [a, b]);
}

/// worker.md section 6a: a ticket waiting on GitHub's checks without a lane
/// takes none of its repo's `lanes` either, so another starts, up to
/// `ci_released`; `yard status` shows both counts.
#[test]
fn a_ticket_on_checks_lets_another_start_and_status_shows_both_counts() {
    let mut world = World::with("ci-released", |text| {
        repo_lanes_of_eight(text, 2).replacen("ci_released = 0\n", "ci_released = 1\n", 1)
    });
    world.pending_ci();
    let [a, b, c, d] = ["a", "b", "c", "d"].map(|title| world.ticket(title, TicketKind::Task));
    let mut started = world.tick();
    started.extend(world.tick());
    assert_eq!(started, [a, b, c]);
    // One waits without a lane and two hold both of the repo's lanes: d waits.
    assert!(!world.tick().contains(&d));
    assert_eq!(world.store.held_by("run@lane-host").unwrap(), [a, b, c]);

    let status = world.ask(&["status"]);
    let lanes = json!({"in_use": 2, "cap": 8, "waiting": 2, "released": 1, "at_merge": 0});
    assert_eq!(status.value["lanes"], lanes);
    assert_eq!(status.value["hosts"][0]["lanes"], lanes);
    for line in [
        "\nlanes: 2 of 8\n",
        "\non checks without a lane: 1\n",
        "; lanes 2 of 8; ",
        "; on checks without a lane 1",
    ] {
        assert!(status.text.contains(line), "{line}: {}", status.text);
    }
}

/// A held ticket whose last record is a park takes no lane; unparked, it
/// waits for a free lane like a new ticket.
#[test]
fn parked_tickets_take_no_lane_and_an_unparked_one_waits_for_one() {
    let mut world = World::with("parked-lanes", |text| repo_lanes_of_eight(text, 2));
    world.pending_ci();
    let [a, b, c, d] = ["a", "b", "c", "d"].map(|title| world.ticket(title, TicketKind::Task));

    assert_eq!(world.tick(), [a, b]);
    park(&world, a, "job_failed");
    park(&world, b, "job_failed");
    assert_eq!(world.store.held_by("run@lane-host").unwrap(), [a, b]);
    assert_eq!(world.tick(), [c, d]);
    let status = world.ask(&["status"]);
    assert!(
        status
            .text
            .contains("\nparked: 2\nparked, claim kept here: t-1, t-2\n"),
        "{}",
        status.text
    );
    assert_eq!(status.value["parked"], json!(["t-1", "t-2"]));

    // c and d hold both lanes: the unparked a waits.
    world.ask(&["unpark", "t-1", "--by", "flywheel", "--why", "go on"]);
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [c, d]);
    assert_eq!(world.last_event(a), "unparked");

    // c parks and frees its lane; a takes it.
    park(&world, c, "job_failed");
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [d, a]);
    let status = world.ask(&["status"]);
    assert!(
        status
            .text
            .contains("\nparked: 2\nparked, claim kept here: t-2, t-3\n"),
        "{}",
        status.text
    );
}

/// `yard status` counts every park on its `parked:` line and names the
/// parked tickets this host still holds on a line of their own.
#[test]
fn status_counts_every_park() {
    let mut world = World::new("parks-count");
    world.pending_ci();
    let status = world.ask(&["status"]);
    assert!(status.text.contains("\nparked: none\n"), "{}", status.text);
    assert!(!status.text.contains("claim kept here"), "{}", status.text);

    // A park no host holds a lane for counts, and no claim-kept line shows.
    let b = world.ticket("b", TicketKind::Task);
    park(&world, b, "questions");
    let status = world.ask(&["status"]);
    assert_eq!(status.value["parks"].as_array().unwrap().len(), 1);
    assert_eq!(status.value["parked"], json!([]));
    assert!(status.text.contains("\nparked: 1\n"), "{}", status.text);
    assert!(!status.text.contains("claim kept here"), "{}", status.text);

    let held = world.ticket("held", TicketKind::Task);
    assert_eq!(world.tick(), [held]);
    park(&world, held, "job_failed");
    let c = world.ticket("c", TicketKind::Task);
    park(&world, c, "ci_failed");

    let status = world.ask(&["status"]);
    assert_eq!(status.value["parks"].as_array().unwrap().len(), 3);
    assert_eq!(status.value["parked"], json!([held.to_string()]));
    assert!(
        status
            .text
            .contains(&format!("\nparked: 3\nparked, claim kept here: {held}\n")),
        "{}",
        status.text
    );
}

/// `yard status` counts a ticket once however often it parked, leaves out a
/// ticket that was unparked or closed, and its `parked:` count equals its
/// `park:` lines.
#[test]
fn status_counts_one_park_per_open_ticket() {
    let world = World::new("parks-once");
    world.pending_ci();
    let lines = |text: &str| text.lines().filter(|l| l.starts_with("park: ")).count();
    let counted = |text: &str| -> usize {
        text.lines()
            .find_map(|l| l.strip_prefix("parked: "))
            .map_or(0, |n| n.parse().unwrap_or(0))
    };

    // Parked, unparked and parked again: once.
    let again = world.ticket("again", TicketKind::Task);
    park(&world, again, "ci_failed");
    world.ask(&[
        "unpark",
        &again.to_string(),
        "--by",
        "flywheel",
        "--why",
        "go on",
    ]);
    park(&world, again, "job_failed");
    park(&world, again, "job_failed");
    // Parked, then closed: not at all.
    let closed = world.ticket("closed", TicketKind::Task);
    park(&world, closed, "ci_failed");
    park(&world, closed, "job_failed");
    world.store.close_ticket(closed).unwrap();
    // A late park on a closed ticket does not show either.
    park(&world, closed, "job_failed");
    let live = world.ticket("live", TicketKind::Task);
    park(&world, live, "questions");

    let status = world.ask(&["status"]);
    assert_eq!(status.value["parks"].as_array().unwrap().len(), 2);
    assert_eq!(lines(&status.text), 2, "{}", status.text);
    assert_eq!(
        counted(&status.text),
        lines(&status.text),
        "{}",
        status.text
    );
    assert!(
        status
            .text
            .contains(&format!("\npark: {again}\tjob_failed\t")),
        "{}",
        status.text
    );
    assert!(
        !status.text.contains(&format!("park: {closed}")),
        "{}",
        status.text
    );
}

/// `yard status` names each ticket whose merge waits on a second review
/// (move.md, "A second review for named paths") and what it waits for.
#[test]
fn status_names_a_merge_waiting_on_a_second_review() {
    let mut world = World::new("second-review");
    world.pending_ci();
    let a = world.ticket("a", TicketKind::Task);
    world.tick();
    let waiting = yard::store::Waiting::new(yard::store::Reason::Merge)
        .cause("second_review")
        .detail("surveyor's approval of c1 (`yard approve`)");
    assert!(world.store.wait_set(a, &waiting).unwrap());
    let status = world.ask(&["status"]);
    assert_eq!(status.value["second_review"][0]["ticket"], json!(a));
    assert!(
        status.text.contains(&format!(
            "\nmerge waits on a second review: {a}: surveyor's approval of c1 (`yard approve`)\n"
        )),
        "{}",
        status.text
    );
}

/// `yard status` names each ticket whose merge waits on a host check, with
/// the host, so a long queue on it shows (repos.md section 2, t-917).
#[test]
fn status_names_a_merge_waiting_on_a_host_check() {
    let mut world = World::new("host-check-wait");
    world.pending_ci();
    let a = world.ticket("a", TicketKind::Task);
    world.tick();
    let waiting = yard::store::Waiting::new(yard::store::Reason::Merge)
        .on("mac")
        .cause("host_check")
        .detail("macos: queued: 1 of 1 job slots are taken");
    assert!(world.store.wait_set(a, &waiting).unwrap());
    let status = world.ask(&["status"]);
    assert_eq!(status.value["host_check"][0]["ticket"], json!(a));
    assert_eq!(status.value["host_check"][0]["host"], json!("mac"));
    assert!(
        status.text.contains(&format!(
            "\nmerge waits on a host check: {a} on mac: macos: queued: 1 of 1 job slots are taken\n"
        )),
        "{}",
        status.text
    );
}

/// `yard status` names each ticket whose conflict waits for an overlapping
/// ticket ahead, and what it waits for (conductor-holes.md section 4).
#[test]
fn status_names_a_conflict_waiting_on_an_overlapping_ticket() {
    let mut world = World::new("overlap-status");
    world.pending_ci();
    let a = world.ticket("a", TicketKind::Task);
    world.tick();
    let waiting = yard::store::Waiting::new(yard::store::Reason::Merge)
        .cause("overlap")
        .detail("waits for t-9 (src/widget.rs)");
    assert!(world.store.wait_set(a, &waiting).unwrap());
    let status = world.ask(&["status"]);
    assert_eq!(status.value["overlap"][0]["ticket"], json!(a));
    assert_eq!(
        status.value["overlap"][0]["detail"],
        json!("waits for t-9 (src/widget.rs)")
    );
    assert!(
        status.text.contains(&format!(
            "\nmerge waits on an overlapping ticket ahead: {a}: waits for t-9 (src/widget.rs)\n"
        )),
        "{}",
        status.text
    );
}

/// `yard status` lists every parked ticket with its reason, taker and age
/// under `parks`; `yard park move` hands one to another role; `yard ticket
/// new` records the filer, which takes a `questions` park.
#[test]
fn status_lists_parks_with_taker_and_a_park_move_changes_the_taker() {
    let (charter, role) = super::enforce::coordinator_role("parks-status");
    let role = role
        .replace("[roles.coordinator]", "[roles.flywheel]")
        .replace("[roles]\n", "[roles]\nsweep_minutes = 15\n");
    let world = World::with("parks-status", |text| text + &role);
    let filed = world.ask(&[
        "ticket",
        "new",
        "--repo",
        "example/widgets",
        "--summary",
        "S",
        "--title",
        "asks",
        "--as-is",
        "--by",
        "flywheel",
    ]);
    let asks = TicketId(filed.value["id"].as_str().unwrap()[2..].parse().unwrap());
    let red = world.ticket("red", TicketKind::Task);
    park(&world, asks, "questions");
    world.clock.advance(Duration::from_secs(5 * 60));
    park(&world, red, "ci_failed");
    world.clock.advance(Duration::from_secs(60 * 60));

    let status = world.ask(&["status"]);
    // Parked tickets take no lane.
    assert_eq!(status.value["lanes"]["in_use"], 0);
    let cap = &status.value["lanes"]["cap"];
    assert!(
        status.text.contains(&format!("\nlanes: 0 of {cap}\n")),
        "{}",
        status.text
    );
    let since = |id: TicketId| world.store.events(id).unwrap().last().unwrap().at;
    assert_eq!(
        status.value["parks"],
        json!([
            {"ticket": asks.to_string(), "reason": "questions", "taker": "flywheel", "since": since(asks), "unparks": null, "sweep_wait": {"since": 1_000_000, "at": 1_800_000}},
            {"ticket": red.to_string(), "reason": "ci_failed", "taker": "flywheel", "since": since(red), "unparks": null, "sweep_wait": {"since": 1_300_000, "at": 1_800_000}},
        ])
    );
    assert!(
        status
            .text
            .contains(&format!("\npark: {asks}\tquestions\tflywheel\t1h 5m")),
        "{}",
        status.text
    );
    assert!(
        status
            .text
            .contains(&format!("\npark: {red}\tci_failed\tflywheel\t1h 0m")),
        "{}",
        status.text
    );

    assert!(
        status.text.contains("\twaiting for sweep at ") && status.text.contains(" (waiting 1h 5m)"),
        "{}",
        status.text
    );
    let red_id = red.to_string();
    world.ask(&[
        "park",
        "move",
        &red_id,
        "--to",
        "switchyard",
        "--why",
        "a runner is down",
        "--by",
        "flywheel",
    ]);
    assert_eq!(world.last_event(red), "park.moved");
    let status = world.ask(&["status"]);
    assert_eq!(status.value["parks"][1]["taker"], "switchyard");
    assert!(status.value["parks"][1]["sweep_wait"].is_null());
    std::fs::remove_file(charter).unwrap();

    world.ask(&["unpark", &red_id, "--by", "switchyard", "--why", "go on"]);
    let status = world.ask(&["status"]);
    assert_eq!(status.value["parks"].as_array().unwrap().len(), 1);
    let request = Request {
        command: Cli::try_parse_from([
            "yard", "--config", "c", "park", "move", &red_id, "--to", "surveyor", "--why", "x",
            "--by", "flywheel",
        ])
        .unwrap()
        .command,
        stdin: String::new(),
        token: None,
    };
    match world.server().answer(&request) {
        Response::Error(error) => assert!(error.contains("is not parked"), "{error}"),
        Response::Ok(output) => panic!("moved a ticket that is not parked: {}", output.text),
    }
}

/// Unparked tickets that wait for a lane do not count as taking one, so
/// they do not block each other.
#[test]
fn unparked_tickets_waiting_for_a_lane_do_not_block_one_another() {
    let mut world = World::with("unparked-queue", |text| repo_lanes_of_eight(text, 2));
    world.pending_ci();
    let [a, b, c, d] = ["a", "b", "c", "d"].map(|title| world.ticket(title, TicketKind::Task));

    assert_eq!(world.tick(), [a, b]);
    park(&world, a, "job_failed");
    park(&world, b, "job_failed");
    assert_eq!(world.tick(), [c, d]);
    world.ask(&["unpark", "t-1", "--by", "flywheel", "--why", "go on"]);
    world.ask(&["unpark", "t-2", "--by", "flywheel", "--why", "go on"]);
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [c, d]);

    // One lane frees: one of the two waiting tickets takes it, not neither.
    park(&world, c, "job_failed");
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [d, a]);
}

/// A record written after an unpark does not let the ticket past the lane
/// cap.
#[test]
fn an_unparked_ticket_still_waits_for_a_lane_after_a_later_record() {
    let mut world = World::with("unparked-tier", |text| repo_lanes_of_eight(text, 2));
    world.pending_ci();
    let [a, b, c] = ["a", "b", "c"].map(|title| world.ticket(title, TicketKind::Task));

    assert_eq!(world.tick(), [a, b]);
    park(&world, a, "job_failed");
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [b, c]);
    world.ask(&["unpark", "t-1", "--by", "flywheel", "--why", "go on"]);
    world.ask(&["ticket", "tier", "t-1", "deep", "--by", "surveyor"]);
    assert_eq!(world.last_event(a), "tier.set");
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [b, c]);
}

/// A parked ticket does not keep its repo to a sweep, nor a parked sweep to
/// itself; unparked, it waits until the sweep, or the ticket beside it, is
/// done.
#[test]
fn a_parked_ticket_does_not_conflict_with_a_sweep_until_unparked() {
    let mut world = World::new("parked-sweep");
    world.pending_ci();
    let sweep = world.ticket("sweep", TicketKind::Sweep);
    let task = world.ticket("task", TicketKind::Task);
    assert_eq!(world.tick(), [sweep]);
    park(&world, sweep, "job_failed");
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [task]);

    // The task runs: the unparked sweep may not start beside it.
    world.ask(&["unpark", "t-1", "--by", "flywheel", "--why", "go on"]);
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [task]);
    park(&world, task, "job_failed");
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [sweep]);

    let mut world = World::new("parked-task");
    world.pending_ci();
    let task = world.ticket("task", TicketKind::Task);
    let sweep = world.ticket("sweep", TicketKind::Sweep);
    assert_eq!(world.tick(), [task]);
    park(&world, task, "job_failed");
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [sweep]);

    // The sweep runs: the unparked task may not start beside it.
    world.ask(&["unpark", "t-1", "--by", "flywheel", "--why", "go on"]);
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [sweep]);
    park(&world, sweep, "job_failed");
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [task]);
}

/// #181: `yard job stop` records who stopped each running job of the
/// ticket, then stops it through the host's runner.
#[test]
fn job_stop_records_the_stop_then_stops_the_tickets_running_job() {
    let world = World::new("job-stop");
    let a = world.ticket("a", TicketKind::Task);
    let run = world.store.start_run(a, "lane-host").unwrap();
    let job = world.store.new_job(run, a, JobKind::Build).unwrap();

    let stopped = world.ask(&["job", "stop", "t-1", "--why", "testing"]);

    assert!(
        stopped.text.starts_with("stopped build job"),
        "{}",
        stopped.text
    );
    let events = world.store.events(a).unwrap();
    let last = events.last().unwrap();
    assert_eq!(last.name, "job.stopped");
    assert_eq!(last.payload["job"], job.id.0);
    assert_eq!(last.payload["by"], "admin");
    assert_eq!(world.lanes.jobs.lock().unwrap().stopped(), [job.key]);
}

/// `yard lane stop` is a stop like `yard job stop`: it records `job.stopped`
/// with the reason and the worktree's head, and reports to flywheel.
#[test]
fn a_lane_stop_records_the_stop_and_reports_it_to_flywheel() {
    use yard::store::{PostFilter, PostKind};

    let world = World::new("lane-stop-records");
    let a = world.ticket("a", TicketKind::Task);
    world
        .store
        .claim(a, "run@lane-host", Duration::from_secs(3600))
        .unwrap();
    let run = world.store.start_run(a, "lane-host").unwrap();
    let job = world.store.new_job(run, a, JobKind::Build).unwrap();

    world.ask(&["lane", "stop", "t-1", "--why", "wrong approach"]);

    let events = world.store.events(a).unwrap();
    let names: Vec<&str> = events.iter().map(|event| event.name.as_str()).collect();
    assert_eq!(names, ["job.stopped", "parked"]);
    assert_eq!(events[0].payload["job"], job.id.0);
    assert_eq!(events[0].payload["by"], "admin");
    assert_eq!(events[0].payload["why"], "wrong approach");
    let reports = world
        .store
        .read_posts(&PostFilter {
            addressee: "flywheel",
            after: 0,
            kind: Some(PostKind::Post),
            open_questions: false,
        })
        .unwrap()
        .into_iter()
        // The press to `all` is a `post` too: keep the one to flywheel.
        .filter(|post| post.addressee == "flywheel")
        .collect::<Vec<_>>();
    assert_eq!(reports.len(), 1, "{reports:?}");
    assert!(reports[0].body.contains("wrong approach"));
}

/// Identities ticket 17: yardd deletes the ref a close saved unmerged work
/// to 30 days after the close, not after the save: a save comes first and a
/// later step of the close can take days.
#[test]
fn yardd_deletes_a_closes_saved_work_30_days_after_the_close_not_the_save() {
    let mut world = World::new("saved-work");
    let a = world.ticket("a", TicketKind::Task);
    let day = |days: u64| Duration::from_secs(days * 24 * 60 * 60);
    let saved = json!({"reference": "refs/yard/closed/t-1", "commit": "abc123"});
    world.store.append_event(a, "close.saved", &saved).unwrap();

    // The close finishes on day 29.
    world.clock.advance(day(29));
    world
        .store
        .append_event(a, "after_merge.done", &json!({"unblocked": []}))
        .unwrap();
    world.store.close_ticket(a).unwrap();

    // Day 31 is 31 days after the save and 2 after the close: kept.
    world.clock.advance(day(2));
    world.tick();
    assert_eq!(world.last_event(a), "after_merge.done");

    // 30 days after the close.
    world.clock.advance(day(28) + WAIT);
    world.tick();
    assert_eq!(world.last_event(a), "close.saved_deleted");
    world.clock.advance(WAIT);
    world.tick();
    let deletions = world.store.events(a).unwrap();
    let deletions = deletions
        .iter()
        .filter(|event| event.name == "close.saved_deleted");
    assert_eq!(deletions.count(), 1);
}

#[test]
fn a_wall_clock_step_back_does_not_delay_a_waiting_ticket() {
    let mut world = World::new("step-back");
    world.pending_ci();
    let a = world.ticket("a", TicketKind::Task);
    assert_eq!(world.tick(), [a]);

    // The wall clock steps back a day; then the wait passes.
    world.clock.step(Timestamp(1_000_000 - 86_400_000));
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [a]);
}

#[test]
fn a_ticket_done_in_one_pass_is_closed_and_not_launched_again() {
    let mut world = World::new("done");
    let a = world.ticket("a", TicketKind::Task);
    assert_eq!(world.tick(), [a]);
    assert_eq!(world.last_event(a), "after_merge.done");
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), []);
}

#[test]
fn a_parked_ticket_is_not_relaunched_until_it_is_unparked() {
    let mut world = World::new("park");
    let a = world.ticket("a", TicketKind::Task);
    {
        let jobs = world.lanes.jobs.lock().unwrap();
        jobs.script(JobKind::Check, JobState::Failed, JobOutput::None);
    }

    assert_eq!(world.tick(), [a]);
    assert_eq!(world.last_event(a), "parked");
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), []);

    let unparked = world.ask(&["unpark", "t-1", "--by", "flywheel", "--why", "go on"]);
    assert_eq!(unparked.value["name"], "unparked");
    assert_eq!(world.tick(), [a]);
    assert_eq!(world.last_event(a), "after_merge.done");
}

/// A record after the park that is not `unparked` or `close.requested`
/// leaves it parked; a close request releases it.
#[test]
fn only_an_unpark_or_a_close_request_releases_a_park() {
    let mut world = World::new("park-release");
    let a = world.ticket("a", TicketKind::Task);
    {
        let jobs = world.lanes.jobs.lock().unwrap();
        jobs.script(JobKind::Check, JobState::Failed, JobOutput::None);
    }
    assert_eq!(world.tick(), [a]);
    assert_eq!(world.last_event(a), "parked");

    world.ask(&["ticket", "tier", "t-1", "deep", "--by", "surveyor"]);
    assert_eq!(world.last_event(a), "tier.set");
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), []);

    world.ask(&[
        "ticket", "close", "t-1", "--note", "dup", "--by", "surveyor",
    ]);
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [a]);
    assert_eq!(world.last_event(a), "after_merge.done");
}

/// A close requested on a ticket with an open blocker is launched: it is in
/// neither the held list nor the ready list.
#[test]
fn a_close_requested_on_a_blocked_ticket_is_launched() {
    let mut world = World::new("close-blocked");
    world.pending_ci();
    let a = world.ticket("a", TicketKind::Task);
    let b = world.ticket("b", TicketKind::Task);
    world.store.block(b, a).unwrap();
    // A request already pending, as one written before D-830-1: a close
    // asked for now of a ticket never placed is done in the command.
    let request = json!({"reason": "dup", "by": "surveyor"});
    world
        .store
        .request_close(b, "close.requested", &request)
        .unwrap();

    assert_eq!(world.tick(), [a, b]);
    assert_eq!(world.last_event(b), "after_merge.done");
    world.clock.advance(WAIT);
    assert!(!world.tick().contains(&b));
}

/// A pass that errors runs again after the wait; the third error in a row
/// parks the ticket with `pass_failed`. A pass that does not error resets
/// the count.
#[test]
fn three_errors_in_a_row_park_the_ticket_and_any_other_pass_resets_the_count() {
    let mut world = World::new("errors");
    world.pending_ci();
    let a = world.ticket("a", TicketKind::Task);
    world.lanes.errors.store(2, Ordering::SeqCst);
    assert_eq!(world.tick(), [a]);
    // An error is retried after the wait, not at once.
    assert_eq!(world.tick(), []);
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [a]);
    // The third pass waits on CI: the count starts again.
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [a]);
    assert_eq!(world.last_event(a), "open_pr.done");

    world.lanes.errors.store(3, Ordering::SeqCst);
    for _ in 0..2 {
        world.clock.advance(WAIT);
        assert_eq!(world.tick(), [a]);
        assert_eq!(world.last_event(a), "open_pr.done");
    }
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [a]);
    let events = world.store.events(a).unwrap();
    let parked = events.last().unwrap();
    assert_eq!(parked.name, "parked");
    assert_eq!(parked.payload["reason"], "pass_failed");
    assert_eq!(parked.payload["step"], "wait_ci");
    let seen = parked.payload["seen"].as_str().unwrap();
    assert!(seen.contains("cannot lock ref"), "{seen}");
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), []);

    world.ask(&["unpark", "t-1", "--by", "flywheel", "--why", "go on"]);
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [a]);
}

/// The question pass parks the ticket; `yard answer` records the answer as
/// a decision the next briefs carry and lets the ticket run on.
#[test]
fn an_answer_unparks_a_ticket_parked_on_questions() {
    let mut world = World::new("answer");
    let a = world.ticket("a", TicketKind::Task);
    {
        let jobs = world.lanes.jobs.lock().unwrap();
        let questions = JobOutput::Questions {
            questions: vec!["Fade or cut?".to_string()],
            description: Default::default(),
            warning: None,
            estimate: None,
            split: Vec::new(),
        };
        jobs.script(JobKind::Questions, JobState::Succeeded, questions);
    }
    assert_eq!(world.tick(), [a]);
    let events = world.store.events(a).unwrap();
    assert_eq!(events.last().unwrap().payload["reason"], "questions");

    let answered = world.ask(&["answer", "t-1", "--by", "surveyor", "--text", "A fade."]);
    assert_eq!(answered.text, "D-1-1 recorded; t-1 may run again");
    let decisions = world.store.decisions(a).unwrap();
    assert!(decisions[0].settled());
    let names: Vec<String> = world
        .store
        .events(a)
        .unwrap()
        .into_iter()
        .map(|e| e.name)
        .collect();
    assert_eq!(names[names.len() - 2..], ["questions.answered", "unparked"]);

    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [a]);
    assert_eq!(world.last_event(a), "after_merge.done");
    let jobs = world.lanes.jobs.lock().unwrap();
    let build = jobs
        .started()
        .into_iter()
        .find(|spec| spec.kind == JobKind::Build);
    assert!(build.unwrap().brief.contains("- D-1-1: A fade."));
}

#[test]
fn an_answer_needs_questions_to_answer() {
    let world = World::new("no-questions");
    world.ticket("a", TicketKind::Task);
    let cli = Cli::try_parse_from([
        "yard", "--config", "c", "answer", "t-1", "--by", "s", "--text", "x",
    ])
    .unwrap();
    let request = Request {
        command: cli.command,
        stdin: String::new(),
        token: None,
    };
    match world.server().answer(&request) {
        Response::Error(error) => assert!(error.contains("no unanswered questions"), "{error}"),
        Response::Ok(output) => panic!("{output:?}"),
    }
}

/// A finding held for surveyor parks the ticket; `yard settle` closes it
/// with a ruling the briefs carry, and the ticket merges.
#[test]
fn settle_closes_findings_held_for_surveyor_with_a_ruling() {
    let mut world = World::new("settle");
    let a = world.ticket("a", TicketKind::Task);
    {
        let jobs = world.lanes.jobs.lock().unwrap();
        let review = JobOutput::Review {
            blocks_main: Vec::new(),
            findings: vec![(
                "UNDECIDED: does a full widget refuse a fifth item?".to_string(),
                Cause::Implementation,
            )],
            notes: Vec::new(),
        };
        jobs.script(JobKind::Review, JobState::Succeeded, review);
        let verify = JobOutput::Verify {
            quotes: Vec::new(),
            reading: None,
            open: vec![yard::types::FindingId(1)],
            blocks_main: Vec::new(),
            new: Vec::new(),
            surveyor: vec![yard::types::FindingId(1)],
            preexisting: Vec::new(),
            causes: Vec::new(),
            elsewhere: Vec::new(),
            titles: Default::default(),
            failed: Vec::new(),
        };
        jobs.script(JobKind::Verify, JobState::Succeeded, verify);
    }
    for _ in 0..10 {
        let events = world.store.events(a).unwrap();
        if events.last().is_some_and(|last| last.name == "parked") {
            break;
        }
        world.tick();
        world.clock.advance(WAIT);
        world.pr_green_at_pushed_head();
    }
    let events = world.store.events(a).unwrap();
    assert_eq!(events.last().unwrap().payload["reason"], "surveyor");

    let settled = world.ask(&[
        "settle",
        "t-1",
        "--by",
        "surveyor",
        "1",
        "--text",
        "It refuses.",
    ]);
    assert!(
        settled.text.starts_with("D-1-1 recorded"),
        "{}",
        settled.text
    );
    assert!(
        settled.text.ends_with("t-1 may run again"),
        "{}",
        settled.text
    );
    assert_eq!(world.last_event(a), "unparked");
    assert!(world.store.decisions(a).unwrap()[0].settled());
    // Settling the last open finding releases the `surveyor` park: the next
    // tick runs the ticket with no `yard unpark`.
    world.clock.advance(WAIT);
    world.tick();
    assert_eq!(world.last_event(a), "after_merge.done");
}

#[test]
fn pause_stops_launching_until_resume() {
    let mut world = World::new("pause");
    let a = world.ticket("a", TicketKind::Task);

    let paused = world.ask(&["pause"]);
    assert_eq!(paused.value["paused"], true);
    assert!(
        paused.text.starts_with("launching: paused"),
        "{}",
        paused.text
    );
    assert_eq!(world.tick(), []);

    world.ask(&["resume"]);
    assert_eq!(world.tick(), [a]);
}

#[test]
fn pause_holds_its_reason_until_resume() {
    let world = World::new("pause-reason");
    let paused = world.ask(&["pause", "--reason", "box upgrade"]);
    assert_eq!(paused.value["pause_reason"], "box upgrade");
    assert!(
        paused.text.starts_with("launching: paused: box upgrade"),
        "{}",
        paused.text
    );
    let resumed = world.ask(&["resume"]);
    assert_eq!(resumed.value["pause_reason"], serde_json::Value::Null);
    let long = "x".repeat(201);
    let refused = ask_as(&world, &["pause", "--reason", &long], own(), None);
    assert!(matches!(refused, Response::Error(_)));
}

/// Settings ticket 4: a restarted `yardd` is still paused, with its reason,
/// who and since; `yard resume` clears the stored pause.
#[test]
fn a_pause_outlives_a_restart_until_resume() {
    let world = World::new("pause-restart");
    let since = world.store.now();
    world.ask(&["pause", "--by", "flywheel", "--reason", "box upgrade"]);
    world.clock.advance(Duration::from_secs(60));
    // A repeat keeps the first pause's since.
    world.ask(&["pause", "--by", "flywheel", "--reason", "box upgrade"]);

    // A restart: `yardd`'s own start-up, on a reopened store.
    let start = || {
        let store = Store::open(&world.config().database, world.clock.clone()).unwrap();
        yard::service::started(world.config(), &store, Vec::new()).unwrap()
    };
    let restarted = start();
    {
        let state = restarted.lock();
        assert!(state.paused);
        assert_eq!(state.pause_reason.as_deref(), Some("box upgrade"));
        assert_eq!(state.paused_by.as_deref(), Some("flywheel"));
        assert_eq!(state.paused_since, Some(since));
    }

    // `yard resume`, sent to the restarted service.
    let cli =
        Cli::try_parse_from(["yard", "--config", "c", "resume", "--why", "upgrade done"]).unwrap();
    let request = Request {
        command: cli.command,
        stdin: String::new(),
        token: None,
    };
    let server = Server {
        shared: restarted,
        ..world.server()
    };
    assert!(matches!(server.answer(&request), Response::Ok(_)));

    let again = start();
    let state = again.lock();
    assert!(!state.paused);
    assert_eq!(state.paused_by, None);
    assert_eq!(state.pause_reason, None);
    assert_eq!(state.paused_since, None);
}

/// A pause or resume whose stored change fails writes no post and leaves
/// launching as it was: the post and the stored pause commit together.
#[test]
fn a_cli_pause_and_resume_write_their_post_and_the_stored_pause_together() {
    let world = World::new("pause-atomic");
    let posts = || {
        world
            .store
            .posts_since(Timestamp(0))
            .unwrap()
            .into_iter()
            .filter(|post| post.kind == yard::store::PostKind::Post)
            .count()
    };
    let db = rusqlite::Connection::open(&world.config().database).unwrap();
    db.execute_batch("ALTER TABLE pause RENAME TO pause_away")
        .unwrap();
    let cli = |args: &[&str]| {
        let cli = Cli::try_parse_from(["yard", "--config", "c"].iter().chain(args)).unwrap();
        Request {
            command: cli.command,
            stdin: String::new(),
            token: None,
        }
    };
    let refused = world.server().answer(&cli(&["pause", "--by", "flywheel"]));
    assert!(matches!(refused, Response::Error(_)));
    assert_eq!(posts(), 0);
    assert!(!world.shared.lock().paused);

    db.execute_batch("ALTER TABLE pause_away RENAME TO pause")
        .unwrap();
    world.ask(&["pause", "--by", "flywheel"]);
    assert_eq!(posts(), 1);
    db.execute_batch("ALTER TABLE pause RENAME TO pause_away")
        .unwrap();
    let refused = world
        .server()
        .answer(&cli(&["resume", "--why", "the box is back"]));
    assert!(matches!(refused, Response::Error(_)));
    assert_eq!(posts(), 1);
    assert!(world.shared.lock().paused);
}

#[test]
fn a_cli_pause_reports_its_by_or_admin_as_who_paused() {
    let world = World::new("pause-by");
    world.ask(&["pause", "--by", "flywheel"]);
    assert_eq!(world.shared.lock().paused_by.as_deref(), Some("flywheel"));
    world.ask(&["resume", "--why", "the box is back"]);
    assert_eq!(world.shared.lock().paused_by, None);
    world.ask(&["pause"]);
    assert_eq!(world.shared.lock().paused_by.as_deref(), Some("admin"));
}

#[test]
fn a_cli_pause_writes_an_action_post_from_its_actor_and_a_repeat_writes_none() {
    let world = World::new("pause-post");
    let store = &world.store;
    let lines = || -> Vec<(String, String)> {
        let mut posts = store.posts_since(yard::types::Timestamp(0)).unwrap();
        posts.retain(|post| post.kind == yard::store::PostKind::Post);
        posts.into_iter().map(|p| (p.sender, p.body)).collect()
    };
    world.ask(&["pause", "--by", "flywheel", "--reason", "maintenance"]);
    world.ask(&["pause", "--by", "flywheel", "--reason", "maintenance"]);
    assert_eq!(
        lines(),
        [(
            "flywheel".to_string(),
            "Paused launching: maintenance".to_string()
        )]
    );
    // Another actor does not take the pause over: it is refused, writes no
    // post and leaves the pause flywheel's.
    let cli =
        Cli::try_parse_from(["yard", "--config", "c", "pause", "--reason", "maintenance"]).unwrap();
    let request = Request {
        command: cli.command,
        stdin: String::new(),
        token: None,
    };
    let response = world.server().answer(&request);
    assert!(
        matches!(&response, Response::Error(error) if error.contains("already paused by flywheel")),
        "{response:?}"
    );
    assert_eq!(lines().len(), 1);
    assert_eq!(world.shared.lock().paused_by.as_deref(), Some("flywheel"));
}

/// A parked ticket this host holds is a claim kept for an unpark, not a lane.
#[test]
fn status_names_a_parked_claim_kept_not_a_lane() {
    let mut world = World::new("claim-kept-text");
    world.pending_ci();
    let a = world.ticket("a", TicketKind::Task);
    assert_eq!(world.tick(), [a]);
    park(&world, a, "job_failed");
    let status = world.ask(&["status"]);
    assert!(
        status
            .text
            .contains("\nparked: 1\nparked, claim kept here: t-1\n"),
        "{}",
        status.text
    );
}
