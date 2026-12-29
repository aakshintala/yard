use super::*;

/// A ticket placed on far-host, which holds its claim, and whose worker is
/// gone: the ticket a role moves to lane-host.
fn placed_far(world: &World, title: &str) -> TicketId {
    let ticket = world.ticket(title, TicketKind::Task);
    let payload = json!({"host": "far-host"});
    world
        .store
        .append_event(ticket, "placed", &payload)
        .unwrap();
    let lease = std::time::Duration::from_secs(600);
    world.store.claim(ticket, "run@far-host", lease).unwrap();
    ticket
}

/// A job of `ticket` on far-host, ended: its id.
fn ended_job(world: &World, ticket: TicketId) -> i64 {
    let run = world.store.start_run(ticket, "far-host").unwrap();
    let job = world.store.new_job(run, ticket, JobKind::Build).unwrap();
    world
        .store
        .finish_job(job.id, JobState::Failed, "failed", None)
        .unwrap();
    job.id.0
}

fn wip(world: &World, ticket: TicketId, name: &str, job: i64) {
    let payload = match name {
        "wip.saved" => json!({"commit": format!("saved{job}"), "after_job": job}),
        _ => json!({"error": "refused", "after_job": job}),
    };
    world.store.append_event(ticket, name, &payload).unwrap();
}

fn last_event(world: &World, ticket: TicketId, name: &str) -> serde_json::Value {
    let events = world.store.events(ticket).unwrap();
    events
        .into_iter()
        .rfind(|row| row.name == name)
        .unwrap()
        .payload
}

/// parks.md section 3, "Moving a placed ticket" (t-199, D-141-1): a ticket
/// that is not parked and has had no job end moves with no `--from-branch`;
/// the move releases the old host's claim and the ticket runs on the new one.
#[test]
fn a_placed_ticket_with_no_job_ended_moves_with_saved_none() {
    let mut world = two_hosts("move-none", |text| text);
    let a = placed_far(&world, "a");

    let moved = world.ask(&["ticket", "mark", "t-1", "host:lane-host"]);
    assert_eq!(moved.value["name"], "placement.moved");
    assert_eq!(
        moved.value["payload"],
        json!({"from": "far-host", "to": "lane-host", "by": "admin", "saved": "none"})
    );
    assert!(
        moved.text.contains("t-1 moved from far-host to lane-host"),
        "{}",
        moved.text
    );
    assert_eq!(placed_on(&world, a).as_deref(), Some("lane-host"));
    assert_eq!(
        world.store.ticket(a).unwrap().host_mark.as_deref(),
        Some("lane-host")
    );
    assert!(world.store.held_by("run@far-host").unwrap().is_empty());

    assert_eq!(world.tick(), [a]);
    assert_eq!(world.store.held_by("run@lane-host").unwrap(), [a]);
    assert_eq!(placed_on(&world, a).as_deref(), Some("lane-host"));
}

/// D-199-1: a ticket parked `environment` moves; the park stays open with
/// its taker and gets one line, and the unpark runs it on the new host.
#[test]
fn a_ticket_parked_environment_moves_and_its_park_stays_open() {
    let mut world = two_hosts("move-parked", |text| text);
    let a = placed_far(&world, "a");
    let job = ended_job(&world, a);
    wip(&world, a, "wip.saved", job);
    park(&world, a, "environment");
    let taker = world.store.parks().unwrap()[0].taker.clone();

    world.ask(&["ticket", "mark", "t-1", "host:lane-host"]);
    let moved = last_event(&world, a, "placement.moved");
    assert_eq!(moved["saved"], format!("saved{job}"));
    assert_eq!(placed_on(&world, a).as_deref(), Some("lane-host"));
    let parks = world.store.parks().unwrap();
    assert_eq!(parks.len(), 1);
    assert_eq!(
        (parks[0].reason.as_str(), &parks[0].taker),
        ("environment", &taker)
    );
    // The park stays open (it is still listed above); the move is its
    // `placement.moved` event, on Activity, and no post (t-697).
    let posts = world.store.posts_since(Timestamp(0)).unwrap();
    assert!(
        !posts.iter().any(|post| post.body.contains("Moved from")),
        "{posts:?}"
    );
    assert!(world.store.parked(a).unwrap());
    assert_eq!(world.tick(), []);

    world.ask(&["unpark", "t-1"]);
    assert_eq!(world.tick(), [a]);
    assert_eq!(world.store.held_by("run@lane-host").unwrap(), [a]);
    assert_eq!(placed_on(&world, a).as_deref(), Some("lane-host"));
}

/// parks.md section 3: a move whose saved work may be stale is refused and
/// writes nothing, and `--from-branch` lets each through.
#[test]
fn a_move_with_no_save_after_the_last_job_is_refused_unless_from_branch() {
    let world = two_hosts("move-unsaved", |text| text);
    type Setup = fn(&World, TicketId);
    // With nothing pushed, `--from-branch` records the newest save, or
    // `none` when there is none (D-396-1).
    let cases: [(&str, Setup, &str, &str); 3] = [
        (
            "no record",
            |world, t| {
                ended_job(world, t);
            },
            "ended and nothing saved its work",
            "none",
        ),
        (
            "failed",
            |world, t| {
                let job = ended_job(world, t);
                wip(world, t, "wip.failed", job);
            },
            "failed (refused)",
            "none",
        ),
        (
            "older",
            |world, t| {
                let job = ended_job(world, t);
                wip(world, t, "wip.saved", job);
                ended_job(world, t);
            },
            "the last save is older than job",
            "saved",
        ),
    ];
    for (n, (case, setup, why, saved)) in cases.into_iter().enumerate() {
        let ticket = placed_far(&world, case);
        setup(&world, ticket);
        let id = format!("t-{}", n + 1);
        let before = world.store.events(ticket).unwrap().len();
        let error = refused(&world, &["ticket", "mark", &id, "host:lane-host"]);
        assert!(
            error.contains(why) && error.contains("--from-branch"),
            "{case}: {error}"
        );
        assert_eq!(world.store.events(ticket).unwrap().len(), before, "{case}");
        assert_eq!(placed_on(&world, ticket).as_deref(), Some("far-host"));
        assert_eq!(world.store.ticket(ticket).unwrap().host_mark, None);

        world.ask(&["ticket", "mark", &id, "host:lane-host", "--from-branch"]);
        let moved = last_event(&world, ticket, "placement.moved");
        assert!(
            moved["saved"].as_str().unwrap().starts_with(saved),
            "{case}: {moved}"
        );
        assert_eq!(placed_on(&world, ticket).as_deref(), Some("lane-host"));
    }
}

/// pipeline.md, D-640-1: a review or verify saves nothing, so the last job
/// a move needs a save after is the last other one; a save after a review,
/// in a record from before, is passed over.
#[test]
fn a_move_after_a_review_needs_only_the_save_after_the_build() {
    let world = two_hosts("move-reviewed", |text| text);
    for (n, saved_after_review) in [false, true].into_iter().enumerate() {
        let ticket = placed_far(&world, &format!("reviewed-{n}"));
        let build = ended_job(&world, ticket);
        wip(&world, ticket, "wip.saved", build);
        let run = world.store.start_run(ticket, "far-host").unwrap();
        let review = world.store.new_job(run, ticket, JobKind::Review).unwrap();
        let ended = world
            .store
            .finish_job(review.id, JobState::Succeeded, "approved", None);
        ended.unwrap();
        if saved_after_review {
            wip(&world, ticket, "wip.saved", review.id.0);
        }

        world.ask(&["ticket", "mark", &format!("t-{}", n + 1), "host:lane-host"]);

        let moved = last_event(&world, ticket, "placement.moved");
        assert_eq!(moved["saved"], format!("saved{build}"), "{moved}");
        assert!(moved.get("after_job").is_none(), "{moved}");
        assert_eq!(placed_on(&world, ticket).as_deref(), Some("lane-host"));
    }
}

/// The push step's success, as the conductor records it.
fn pushed(world: &World, ticket: TicketId) {
    let payload = json!({"commit": "pushed1"});
    world
        .store
        .append_event(ticket, "push.done", &payload)
        .unwrap();
}

/// t-396, D-396-1: a ticket whose wip saves all failed and whose branch was
/// never pushed moves with `--from-branch` as `saved: none`, giving up the
/// old host's worktree; the new host takes it and starts from main.
#[test]
fn a_move_with_every_save_failed_and_nothing_pushed_records_saved_none() {
    let mut world = two_hosts("move-nothing-pushed", |text| text);
    let a = placed_far(&world, "a");
    let first = ended_job(&world, a);
    wip(&world, a, "wip.failed", first);
    let last = ended_job(&world, a);
    wip(&world, a, "wip.failed", last);

    world.ask(&["ticket", "mark", "t-1", "host:lane-host", "--from-branch"]);
    let moved = last_event(&world, a, "placement.moved");
    assert_eq!(moved["saved"], "none");
    assert_eq!(moved["after_job"], json!(last));
    assert!(!yard::dispatcher::saved_given_up(
        &world.store.events(a).unwrap()
    ));
    assert!(world.store.held_by("run@far-host").unwrap().is_empty());
    assert_eq!(world.tick(), [a]);
    assert_eq!(world.store.held_by("run@lane-host").unwrap(), [a]);

    // The pass on the new host runs the ticket from a fresh claim; it does
    // not park for want of the old host's worktree.
    let after: Vec<_> = world
        .store
        .events(a)
        .unwrap()
        .into_iter()
        .skip_while(|event| event.name != "placement.moved")
        .map(|event| event.name)
        .collect();
    assert!(after.contains(&"claim.done".to_string()), "{after:?}");
    assert!(after.contains(&"build.done".to_string()), "{after:?}");
    assert!(!after.contains(&"parked".to_string()), "{after:?}");
}

/// t-396: a move with the branch pushed keeps today's behaviour:
/// `--from-branch` records `branch`, even with a newer save in the record.
#[test]
fn a_move_from_the_branch_with_the_branch_pushed_records_branch() {
    let world = two_hosts("move-pushed", |text| text);
    let a = placed_far(&world, "a");
    let first = ended_job(&world, a);
    pushed(&world, a);
    wip(&world, a, "wip.saved", first);
    let last = ended_job(&world, a);
    wip(&world, a, "wip.failed", last);

    world.ask(&["ticket", "mark", "t-1", "host:lane-host", "--from-branch"]);
    let moved = last_event(&world, a, "placement.moved");
    assert_eq!(moved["saved"], "branch");
    assert_eq!(moved["after_job"], json!(last));
    assert!(yard::dispatcher::saved_given_up(
        &world.store.events(a).unwrap()
    ));
}

/// D-396-1: job 1 saved, job 2's save failed, nothing pushed. The move
/// starts the new host from job 1's save and gives up job 2's work; that
/// save stands for a later move until another job ends.
#[test]
fn a_move_from_the_branch_with_only_an_older_save_starts_from_that_save() {
    let world = two_hosts("move-older-save", |text| text);
    let a = placed_far(&world, "a");
    let first = ended_job(&world, a);
    wip(&world, a, "wip.saved", first);
    let second = ended_job(&world, a);
    wip(&world, a, "wip.failed", second);

    world.ask(&["ticket", "mark", "t-1", "host:lane-host", "--from-branch"]);
    let moved = last_event(&world, a, "placement.moved");
    assert_eq!(moved["saved"], format!("saved{first}"));
    assert_eq!(moved["after_job"], json!(second));
    // The new host starts from job 1's commit, which the move names: the
    // conductor locates with `Start::Commit` and resets a kept local branch.
    assert!(!yard::dispatcher::saved_given_up(
        &world.store.events(a).unwrap()
    ));

    world.ask(&["ticket", "mark", "t-1", "host:far-host"]);
    // Moving back records the same start, still carrying the job given up,
    // so the conductor resets the local branch this host kept.
    let back = last_event(&world, a, "placement.moved");
    assert_eq!(back["saved"], format!("saved{first}"));
    assert_eq!(back["after_job"], json!(second));

    // A job that ends after the move needs its own save.
    let third = ended_job(&world, a);
    wip(&world, a, "wip.failed", third);
    let error = refused(&world, &["ticket", "mark", "t-1", "host:lane-host"]);
    assert!(
        error.contains("failed (refused)") && error.contains("--from-branch"),
        "{error}"
    );
}

/// parks.md section 3: a move that gave the saved work up (`--from-branch`)
/// stays given up across a later move with no new save between; a save that
/// follows ends it.
#[test]
fn a_second_move_keeps_the_saved_work_given_up_until_a_new_save() {
    let world = two_hosts("move-twice", |text| text);
    let a = placed_far(&world, "a");
    let job = ended_job(&world, a);
    pushed(&world, a);
    wip(&world, a, "wip.saved", job);
    world.ask(&["ticket", "mark", "t-1", "host:lane-host", "--from-branch"]);
    assert!(yard::dispatcher::saved_given_up(
        &world.store.events(a).unwrap()
    ));

    world.ask(&["ticket", "mark", "t-1", "host:far-host"]);
    assert_eq!(last_event(&world, a, "placement.moved")["saved"], "branch");
    assert!(yard::dispatcher::saved_given_up(
        &world.store.events(a).unwrap()
    ));

    // A job on the new host ends and saves: the next move carries that save.
    let next = ended_job(&world, a);
    wip(&world, a, "wip.saved", next);
    assert!(!yard::dispatcher::saved_given_up(
        &world.store.events(a).unwrap()
    ));
    world.ask(&["ticket", "mark", "t-1", "host:lane-host"]);
    assert_eq!(
        last_event(&world, a, "placement.moved")["saved"],
        format!("saved{next}")
    );
}

/// parks.md section 3: the give-up covers the jobs that had ended at the
/// move. A job that ends after it, with its save failed, is not given up:
/// the next move is refused unless `--from-branch` is given again.
#[test]
fn a_second_move_after_a_failed_save_of_a_later_job_is_refused() {
    let world = two_hosts("move-twice-failed", |text| text);
    let a = placed_far(&world, "a");
    let job = ended_job(&world, a);
    pushed(&world, a);
    wip(&world, a, "wip.saved", job);
    world.ask(&["ticket", "mark", "t-1", "host:lane-host", "--from-branch"]);
    assert_eq!(
        last_event(&world, a, "placement.moved")["after_job"],
        json!(job)
    );

    let next = ended_job(&world, a);
    wip(&world, a, "wip.failed", next);
    let before = world.store.events(a).unwrap().len();
    let error = refused(&world, &["ticket", "mark", "t-1", "host:far-host"]);
    assert!(
        error.contains("failed (refused)") && error.contains("--from-branch"),
        "{error}"
    );
    assert_eq!(world.store.events(a).unwrap().len(), before);

    world.ask(&["ticket", "mark", "t-1", "host:far-host", "--from-branch"]);
    assert_eq!(last_event(&world, a, "placement.moved")["saved"], "branch");
}

/// parks.md section 3, "The old host": a ticket moved off a host is one the
/// host's registration removes the worktree of, until it is placed there
/// again.
#[test]
fn a_ticket_moved_off_a_host_is_listed_for_its_worktree_to_go_until_it_moves_back() {
    use yard::service::hosts::moved_from;
    let world = two_hosts("move-cleanup", |text| text);
    let a = placed_far(&world, "a");
    assert_eq!(moved_from(&world.store, "far-host").unwrap(), []);

    world.ask(&["ticket", "mark", "t-1", "host:lane-host"]);
    assert_eq!(moved_from(&world.store, "far-host").unwrap(), [a]);
    assert_eq!(moved_from(&world.store, "lane-host").unwrap(), []);
    // Moved, not closed: the ticket stays open.
    assert_eq!(
        world.store.ticket(a).unwrap().state,
        yard::store::TicketState::Open
    );

    world.ask(&["ticket", "mark", "t-1", "host:far-host"]);
    assert_eq!(moved_from(&world.store, "far-host").unwrap(), []);
    assert_eq!(moved_from(&world.store, "lane-host").unwrap(), [a]);
}

/// A move decided on a placement that another move has since changed is
/// refused and writes nothing: two moves of one ticket do not both stand.
#[test]
fn a_move_from_a_host_the_ticket_has_left_is_refused() {
    let world = two_hosts("move-stale", |text| text);
    let a = placed_far(&world, "a");
    world.ask(&["ticket", "mark", "t-1", "host:lane-host"]);
    let before = world.store.events(a).unwrap().len();

    // The second move read `far-host` as the source before the first
    // committed.
    let error = world
        .store
        .move_placement(a, "far-host", "lane-host", "admin", false)
        .unwrap_err()
        .to_string();
    assert!(error.contains("placed on lane-host now"), "{error}");
    assert_eq!(world.store.events(a).unwrap().len(), before);
}

/// parks.md section 3: a ticket whose job has not ended is not moved, nor
/// one parked `workflow_edit`, whose held commit is on the old host
/// (D-199-1).
#[test]
fn a_move_is_refused_while_a_job_runs_and_for_a_workflow_edit_park() {
    let world = two_hosts("move-refused", |text| text);
    let a = placed_far(&world, "a");
    let run = world.store.start_run(a, "far-host").unwrap();
    let job = world.store.new_job(run, a, JobKind::Build).unwrap();
    let error = refused(&world, &["ticket", "mark", "t-1", "host:lane-host"]);
    assert!(
        error.contains(&format!("job {} has not ended", job.id.0))
            && error.contains("yard job cancel"),
        "{error}"
    );
    assert_eq!(placed_on(&world, a).as_deref(), Some("far-host"));

    let b = placed_far(&world, "b");
    park(&world, b, "workflow_edit");
    let error = refused(
        &world,
        &["ticket", "mark", "t-2", "host:lane-host", "--from-branch"],
    );
    assert!(
        error.contains("parked workflow_edit") && error.contains("yard park bundle t-2"),
        "{error}"
    );
    assert_eq!(placed_on(&world, b).as_deref(), Some("far-host"));
}

/// A model served by a harness need not repeat its name in the model entry.
#[test]
fn ticket_mark_accepts_the_harness_serving_unnamed_model_entries() {
    let world = World::with("not-harness-resolved", |text| text);
    let ticket = world.ticket("a", TicketKind::Task);
    let marked = world.ask(&["ticket", "mark", "t-1", "not-harness:claude"]);
    assert!(
        marked.text.contains("t-1 marked not-harness:claude"),
        "{}",
        marked.text
    );
    assert_eq!(world.store.ticket(ticket).unwrap().not_harness, ["claude"]);
}

/// move.md section 9: `yard ticket mark <id> not-harness:<name>` refuses a
/// name no list entry carries, sets and clears the mark on one ticket, and
/// `--clear not-harness:<name> --all <repo>` removes it from every ticket
/// of that repo and no other.
#[test]
fn ticket_mark_not_harness_sets_clears_and_clears_a_whole_repo() {
    let world = World::with("not-harness-mark", |text| {
        text.replacen(
            "models = [\"claude-\", \"model-a\", \"model-b\"]",
            "models = [\"claude-\", \"model-b\"]",
            1,
        )
        .replacen(
            "models = [\"fiber/\"]",
            "models = [\"fiber/\", \"model-a\"]",
            1,
        )
    });
    let a = world.ticket("a", TicketKind::Task);
    let b = world.ticket("b", TicketKind::Task);
    let elsewhere = NewTicket {
        github_issue: None,
        repo: "example/other".to_string(),
        title: "elsewhere".to_string(),
        body: String::new(),
        kind: TicketKind::Task,
        internal: false,
        blocked_by: Vec::new(),
        tier: Tier::Normal,
    };
    let other = world.store.new_ticket(&elsewhere).unwrap().id;
    let marks = |id| world.store.ticket(id).unwrap().not_harness;
    for (args, why) in [
        (
            &["ticket", "mark", "t-1", "not-harness:codex"][..],
            "no model list entry has harness codex",
        ),
        (&["ticket", "mark", "t-1", "not-harness:"], "is not a mark"),
        (
            &[
                "ticket",
                "mark",
                "t-1",
                "host",
                "--all",
                "example/widgets",
                "--clear",
            ],
            "--all <repo> takes the mark alone",
        ),
        (
            &[
                "ticket",
                "mark",
                "host",
                "--clear",
                "--all",
                "example/widgets",
            ],
            "--all clears a not-harness:<name> mark only",
        ),
    ] {
        let error = refused(&world, args);
        assert!(error.contains(why), "{args:?}: {error}");
    }
    assert!(marks(a).is_empty());

    let marked = world.ask(&["ticket", "mark", "t-1", "not-harness:fiber"]);
    assert!(
        marked.text.contains("t-1 marked not-harness:fiber"),
        "{}",
        marked.text
    );
    assert_eq!(marks(a), ["fiber"]);
    let shown = world.ask(&["ticket", "show", "t-1"]);
    assert_eq!(shown.value["not_harness"], serde_json::json!(["fiber"]));
    assert!(
        shown.text.contains("marked: not-harness:fiber"),
        "{}",
        shown.text
    );
    world.ask(&["ticket", "mark", "t-1", "not-harness:fiber", "--clear"]);
    assert!(marks(a).is_empty());

    for id in [a, b, other] {
        world
            .store
            .set_not_harness(id, "fiber", false, "surveyor")
            .unwrap();
    }
    let cleared = world.ask(&[
        "ticket",
        "mark",
        "--clear",
        "not-harness:fiber",
        "--all",
        "example/widgets",
    ]);
    assert_eq!(cleared.value["cleared"], serde_json::json!(["t-1", "t-2"]));
    assert!(marks(a).is_empty() && marks(b).is_empty());
    assert_eq!(marks(other), ["fiber"]);
}
