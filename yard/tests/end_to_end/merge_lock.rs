use super::*;

#[path = "merge_turns.rs"]
mod merge_turns;

/// The amendment of 2026-12-06: a pass held after its second read of the
/// counter, under the gate, has decided on the counter it read, and
/// `trust-on` returns only once that pass's call has returned: no post goes
/// out after `trust-on` on a decision made before it.
#[test]
fn trust_on_returns_only_after_a_post_under_way_has_returned() {
    use yard::conductor::review_gate::{Act, ReviewGate};
    let (world, path) = world_on_file();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let gate = ReviewGate::of(&world.store);
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    let done_rx_held = Arc::new(Mutex::new(done_rx));
    let done_rx = done_rx_held.clone();
    let thread = Arc::new(Mutex::new(None));
    let spawned = thread.clone();
    let watched = gate.clone();
    gate.hold_after_check(Some(Box::new(move |act| {
        if act != Act::Post || spawned.lock().unwrap().is_some() {
            return;
        }
        let path = path.clone();
        let done_tx = done_tx.clone();
        *spawned.lock().unwrap() = Some(std::thread::spawn(move || {
            let trust = trust_on_at(&path, Duration::from_secs(30));
            done_tx.send(trust.is_ok()).unwrap();
        }));
        // trust-on waits for this post, which is under way: hold the post
        // until trust-on is waiting on the gate, and check it has not
        // returned meanwhile.
        let until = std::time::Instant::now() + Duration::from_secs(10);
        while watched.waiting() == 0 {
            assert!(std::time::Instant::now() < until, "trust-on never waited");
            std::thread::yield_now();
        }
        assert_eq!(watched.under_way(), 1);
        assert!(
            done_rx_held.lock().unwrap().try_recv().is_err(),
            "trust-on returned while a post was under way"
        );
    })));
    let jobs = review_worker_runs(&world);
    let _ = world.conductor_over("lane-a", &jobs).run(ticket);
    gate.hold_after_check(None);
    // Posted on the decision made under the gate before trust-on.
    assert_eq!(
        world.code_host.statuses()[0],
        (sha("c1"), ReviewStatus::Approved)
    );
    assert!(
        done_rx
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(10))
            .unwrap()
    );
    thread.lock().unwrap().take().unwrap().join().unwrap();
    assert!(world.store.review_trusted().unwrap());
}

/// The amendment of 2026-12-06: `trust-on` waits for a call under way no
/// longer than a call to GitHub may take, and then is refused, raising
/// nothing; the pass's post, decided before it, goes out.
#[test]
fn trust_on_waits_for_a_post_under_way_no_longer_than_its_limit() {
    use yard::conductor::review_gate::{Act, ReviewGate};
    let (world, path) = world_on_file();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let gate = ReviewGate::of(&world.store);
    let refused = Arc::new(Mutex::new(None));
    let seen = refused.clone();
    gate.hold_after_check(Some(Box::new(move |act| {
        if act == Act::Post && seen.lock().unwrap().is_none() {
            let path = path.clone();
            let trust = std::thread::spawn(move || trust_on_at(&path, Duration::from_millis(100)));
            *seen.lock().unwrap() = Some(trust.join().unwrap());
        }
    })));
    let jobs = review_worker_runs(&world);
    let _ = world.conductor_over("lane-a", &jobs).run(ticket);
    gate.hold_after_check(None);
    let refused = refused
        .lock()
        .unwrap()
        .take()
        .expect("the post was never held");
    let error = refused.unwrap_err();
    assert!(error.contains("still under way"), "{error}");
    assert!(!world.store.review_trusted().unwrap());
    assert_eq!(world.store.review_epoch().unwrap(), 0);
    assert_eq!(
        world.code_host.statuses(),
        [(sha("c1"), ReviewStatus::Approved)]
    );
}

/// Appends a `placement.moved` to the ticket's own host with `saved`, as
/// `yard ticket mark <t> host:<name>` writes it (parks.md section 3).
fn moved(world: &World, ticket: TicketId, saved: &str) {
    let events = world.store.events(ticket).unwrap();
    let placed = events.iter().find(|event| event.name == "placed").unwrap();
    let host = placed.payload["host"].as_str().unwrap();
    let payload =
        serde_json::json!({ "from": "gone", "to": host, "by": "flywheel", "saved": saved });
    world
        .store
        .append_event(ticket, "placement.moved", &payload)
        .unwrap();
}

#[test]
fn a_move_from_the_branch_relocates_without_the_saved_work() {
    let world = World::new();
    let ticket = parked_at_check(&world);
    let before = world.git.located_from_saved().len();
    moved(&world, ticket, "branch");

    assert_eq!(world.run(ticket), done());
    let from_saved = world.git.located_from_saved().split_off(before);
    assert!(!from_saved.is_empty());
    assert!(from_saved.iter().all(|saved| !saved), "{from_saved:?}");
}

#[test]
fn a_move_removes_the_worktree_this_host_holds_from_an_earlier_stay_once() {
    let world = World::new();
    let ticket = parked_at_check(&world);
    let recorded = world.git.worktree(REPO, ticket).unwrap();
    moved(&world, ticket, "abc123");
    world.git.locate_next(Located::Rerooted {
        worktree: recorded,
        commit: sha("c1"),
    });
    // Without the move the run removes the worktree once, when it closes.
    let control = World::new();
    let other = parked_at_check(&control);
    assert_eq!(control.run(other), done());

    assert_eq!(world.run(ticket), done());
    assert_eq!(world.git.removed().len(), control.git.removed().len() + 1);
    // The new worktree is recorded: a later pass leaves it alone.
    let record = world.record(ticket);
    assert!(
        record.contains(&"worktree.rerooted".to_string()),
        "{record:?}"
    );
    let moved_at = record.iter().position(|name| name == "placement.moved");
    let rerooted_at = record.iter().position(|name| name == "worktree.rerooted");
    assert!(moved_at < rerooted_at, "{record:?}");
}

#[test]
fn a_move_with_nothing_saved_and_nothing_pushed_starts_a_fresh_worktree() {
    let world = World::new();
    let ticket = parked_at_check(&world);
    moved(&world, ticket, "none");
    world.git.locate_next(Located::Missing);
    let made = world.git.worktree_calls();
    let fresh = world.git.fresh_worktree_calls();

    assert_eq!(world.run(ticket), done());
    assert!(world.git.worktree_calls() > made);
    // t-461: the fresh worktree never reads the wip ref, which a save that
    // failed or went unrecorded may have moved.
    assert_eq!(world.git.fresh_worktree_calls(), fresh + 1);
    assert!(
        world
            .record(ticket)
            .contains(&"worktree.rerooted".to_string())
    );

    // A move with saved work and nothing pushed still parks.
    let world = World::new();
    let ticket = parked_at_check(&world);
    moved(&world, ticket, "abc123");
    world.git.locate_next(Located::Missing);
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::JobFailed);
}

/// t-396: every wip save failed and nothing was pushed. The move with
/// `--from-branch` records `saved: none`, and the next pass makes a fresh
/// worktree instead of parking for the old host's.
#[test]
fn a_move_after_every_save_failed_starts_a_fresh_worktree() {
    let world = World::new();
    world.git.fail_next_wip_saves(u32::MAX);
    let ticket = parked_at_check(&world);
    let events = world.store.events(ticket).unwrap();
    assert!(events.iter().any(|event| event.name == "wip.failed"));
    assert!(!events.iter().any(|event| event.name == "wip.saved"));
    let host = events
        .iter()
        .find(|event| event.name == "placed")
        .unwrap()
        .payload["host"]
        .as_str()
        .unwrap()
        .to_string();
    world.git.fail_next_wip_saves(0);

    world
        .store
        .move_placement(ticket, &host, &host, "flywheel", true)
        .unwrap();
    let moved = world.store.events(ticket).unwrap();
    let moved = moved
        .iter()
        .rfind(|event| event.name == "placement.moved")
        .unwrap();
    assert_eq!(moved.payload["saved"], "none");
    // This world's conductor claims under its own holder name, not the
    // host's: the mark the move set is not what is under test.
    world.store.set_host_mark(ticket, None, "flywheel").unwrap();
    world.git.locate_next(Located::Missing);
    let made = world.git.worktree_calls();

    assert_eq!(world.run(ticket), done());
    assert!(world.git.worktree_calls() > made);
    assert!(
        world
            .record(ticket)
            .contains(&"worktree.rerooted".to_string())
    );
    // A local ticket branch this host kept is dropped, not reused.
    assert_eq!(world.git.located_starts().last(), Some(&Start::Base));
}

/// A save GitHub refuses for a workflow edit is recorded as kept on yardd's
/// host, and the moved ticket starts from that commit, not the wip ref.
#[test]
fn a_move_after_a_refused_workflow_save_starts_from_the_kept_commit() {
    let world = World::new();
    world.git.fail_next_wip_saves(u32::MAX);
    world.git.keep_refused_saves();
    let ticket = parked_at_check(&world);
    let events = world.store.events(ticket).unwrap();
    assert!(!events.iter().any(|event| event.name == "wip.failed"));
    let saved = events
        .iter()
        .rfind(|event| event.name == "wip.saved")
        .unwrap();
    assert_eq!(saved.payload["kept"], true);
    let kept = CommitSha(saved.payload["commit"].as_str().unwrap().into());
    let placed = events.iter().find(|event| event.name == "placed").unwrap();
    let host = placed.payload["host"].as_str().unwrap();
    world
        .store
        .move_placement(ticket, host, host, "flywheel", false)
        .unwrap();
    // As in the test above: the mark is not what is under test.
    world.store.set_host_mark(ticket, None, "flywheel").unwrap();
    let before = world.git.located_starts().len();

    assert_eq!(world.run(ticket), done());
    let starts = world.git.located_starts().split_off(before);
    assert_eq!(starts.first(), Some(&Start::Kept(kept)));
}

/// Only a refusal for a workflow edit is kept: another failed save records
/// `wip.failed`, even where the host could keep it.
#[test]
fn a_save_that_fails_for_another_reason_is_not_kept() {
    let world = World::new();
    world.git.fail_next_wip_saves(u32::MAX);
    world
        .git
        .fail_wip_saves_with("could not read from remote repository");
    world.git.keep_refused_saves();
    let ticket = parked_at_check(&world);
    let events = world.store.events(ticket).unwrap();
    assert!(events.iter().any(|event| event.name == "wip.failed"));
    assert!(!events.iter().any(|event| event.name == "wip.saved"));
    assert_eq!(world.git.kept_saves(), []);
}

/// D-396-1: a move that gave later jobs' work up names its start, and the
/// new host starts from that commit, not the mutable wip ref, and resets a
/// local ticket branch it kept to it.
#[test]
fn a_move_that_gave_work_up_starts_from_the_commit_it_recorded() {
    let world = World::new();
    let ticket = parked_at_check(&world);
    let events = world.store.events(ticket).unwrap();
    let placed = events.iter().find(|event| event.name == "placed").unwrap();
    let host = placed.payload["host"].as_str().unwrap();
    let payload = serde_json::json!({
        "from": "gone", "to": host, "by": "flywheel", "saved": "abc123", "after_job": 1
    });
    world
        .store
        .append_event(ticket, "placement.moved", &payload)
        .unwrap();

    assert_eq!(world.run(ticket), done());
    let starts = world.git.located_starts();
    assert_eq!(
        starts.iter().find(|start| **start != Start::Wip),
        Some(&Start::Commit(CommitSha("abc123".into())))
    );
}

#[test]
fn a_move_from_a_saved_commit_relocates_from_the_saved_work() {
    let world = World::new();
    let ticket = parked_at_check(&world);
    let before = world.git.located_from_saved().len();
    moved(&world, ticket, "abc123");

    assert_eq!(world.run(ticket), done());
    let from_saved = world.git.located_from_saved().split_off(before);
    assert!(!from_saved.is_empty());
    assert!(from_saved.iter().all(|saved| *saved), "{from_saved:?}");
}

#[test]
fn a_refused_merge_check_quotes_the_refusal() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let line = "scripts/check: FAIL (exit 75): not started: no room";
    world.jobs.script(
        JobKind::Check,
        JobState::Succeeded,
        super::check_failures::check_ended("0"),
    );
    world.jobs.script_text(
        JobKind::Check,
        JobState::Failed,
        super::check_failures::check_ended("exit 75"),
        &format!("{line}\ncp: failed\n"),
    );
    let Outcome::Park(report) = drive_with(&world, &merge_checked(&world), ticket) else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::JobFailed);
    assert!(report.seen.contains(line), "{}", report.seen);
}

#[test]
fn merge_check_slot_timeouts_wait_without_parking() {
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
    world.jobs.script(
        JobKind::Check,
        JobState::Succeeded,
        super::check_failures::check_ended("0"),
    );
    let started = |kind| {
        if kind == JobKind::Check && world.jobs.started().last().unwrap().command.is_some() {
            let job = world.store.jobs(ticket).unwrap().pop().unwrap();
            world
                .store
                .record_slot_wait(ticket, &job.key, "full")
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
        jobs: &jobs,
        ..merge_checked(&world)
    };
    for count in 1..=3 {
        world.jobs.script(
            JobKind::Check,
            JobState::Failed,
            super::check_failures::check_ended("exit 75"),
        );
        let outcome = conductor.run(ticket).unwrap().outcome;
        assert!(
            matches!(
                outcome,
                Outcome::Wait {
                    step: Step::Merge,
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
        drive_with(&world, &merge_checked(&world), ticket),
        Outcome::Done
    );
}

/// The world's conductor with the repo's `merge_check` set.
pub(super) fn merge_checked(world: &World) -> Conductor<'_> {
    merge_checked_as(world, "lane-a")
}

/// Main moves on after claim and the build preflight.
pub(super) fn main_moves_before_the_merge(world: &World, merge: MergeMain) {
    world.git.set_merge_main_after(2, merge);
}

/// The check jobs that ran the repo's `merge_check`.
fn merge_checks(world: &World) -> Vec<JobSpec> {
    let checks = jobs_of(world, JobKind::Check);
    checks
        .into_iter()
        .filter(|spec| spec.command.is_some())
        .collect()
}

/// [`merge_checked`] claiming as `holder`.
fn merge_checked_as<'a>(world: &'a World, holder: &str) -> Conductor<'a> {
    let mut conductor = world.conductor(holder);
    let repo = conductor.repo_mut();
    repo.merge_check = Some("scripts/merge-check.sh".to_string());
    repo.migrations = None;
    repo.generated = Vec::new();
    conductor
}

pub(super) const MERGE_LOCK: Duration = Duration::from_secs(60);

pub(super) fn repo_of(world: &World, ticket: TicketId) -> String {
    world.store.ticket(ticket).unwrap().repo
}

/// A wait at the merge step on `repo`'s merge lock, held by `holder`.
fn waits_on_merge_lock(outcome: &Outcome, repo: &str, holder: TicketId) -> bool {
    matches!(
        outcome,
        Outcome::Wait {
            step: Step::Merge,
            on: Wait::Held(_, yard::ports::HeldBy::MergeLock { repo: held, holder: by }),
        } if held == repo && *by == holder
    )
}

/// A merge-checking conductor whose merge lock lasts `lease`.
fn merge_checked_for<'a>(world: &'a World, lease: Duration) -> Conductor<'a> {
    let mut conductor = merge_checked(world);
    conductor.config_mut().merge_lock_lease_override = Some(lease);
    conductor.repo_mut().pull_requests = Default::default();
    conductor
}

/// The fake clock runs on in steps inside the lease, `steps` of them, and
/// each waits until the lock's keeper has renewed it, as a clock that runs
/// continuously gives it time to. The lock's end is read through `db`.
fn run_clock_on(clock: &FakeClock, db: &std::path::Path, steps: u32) {
    let db = rusqlite::Connection::open(db).unwrap();
    for _ in 0..steps {
        clock.advance(Duration::from_millis(200));
        let want = clock.now().0 + 250;
        let start = std::time::Instant::now();
        loop {
            let ends: i64 = db
                .query_row("SELECT expires_at FROM merge_locks", [], |row| row.get(0))
                .unwrap();
            if ends >= want {
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(10), "no renewal");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

/// t-473: two tickets merging into one repo at once run their check and
/// merge one after the other. The first is inside its merge call while the
/// clock runs on past several leases: its lock holds, and the second waits,
/// with no check run, no refusal and no park. Once the first has merged, the
/// second reads main as the first left it and checks against that.
#[test]
fn two_tickets_merging_into_one_repo_check_and_merge_one_after_the_other() {
    use std::sync::mpsc::channel;
    const LEASE: Duration = Duration::from_millis(300);
    let (second_world, _) = file_world("overlap-b");
    let db = second_world.passes.join("yard.db");
    let clock = second_world.clock.clone();
    let first = second_world.ticket(TicketKind::Task, &[]);
    let second = second_world.ticket(TicketKind::Task, &[]);
    let repo = repo_of(&second_world, first);
    let (in_merge, merge_called) = channel::<()>();
    let (release, released) = channel::<()>();

    let first_pass = {
        let (db, clock) = (db.clone(), clock.clone());
        std::thread::spawn(move || {
            let world = World {
                passes: passes_dir("overlap-a"),
                store: Store::open(&db, clock.clone()).unwrap(),
                clock: clock.clone(),
                code_host: FakeCodeHost::new(),
                jobs: FakeJobRunner::new(),
                git: FakeGit::new(),
                pipelines: Default::default(),
            };
            // The local check, then the merge check, during which the clock
            // runs on past the lease.
            world.jobs.on_start(JobKind::Check, |_| {});
            let (clock, db) = (clock.clone(), db.clone());
            world.jobs.on_start(JobKind::Check, move |_| {
                run_clock_on(&clock, &db, 3);
            });
            world.code_host.before_next_merge(move || {
                in_merge.send(()).unwrap();
                released.recv().unwrap();
            });
            main_moves_before_the_merge(&world, MergeMain::Merged(sha("m1")));
            drive_with(&world, &merge_checked_for(&world, LEASE), first)
        })
    };
    // The first pass is inside its merge call, holding the lock.
    merge_called.recv().unwrap();
    assert_eq!(
        second_world.store.merge_lock_holder(&repo).unwrap(),
        Some(first)
    );
    run_clock_on(&clock, &db, 5);

    // The second ticket reaches the merge step meanwhile, a second lease past
    // the first's last renewal and several past its take.
    let outcome = drive_with(
        &second_world,
        &merge_checked_for(&second_world, LEASE),
        second,
    );
    assert!(waits_on_merge_lock(&outcome, &repo, first), "{outcome:?}");
    assert!(merge_checks(&second_world).is_empty());
    let record = second_world.record(second);
    for name in ["merge.done", "merge.refused", "parked"] {
        assert!(!record.contains(&name.to_string()), "{record:?}");
    }

    // The first merges, and its lock goes with the merge call.
    release.send(()).unwrap();
    assert_eq!(first_pass.join().unwrap(), Outcome::Done);
    assert_eq!(second_world.store.merge_lock_holder(&repo).unwrap(), None);
    let merged = second_world
        .store
        .events(first)
        .unwrap()
        .into_iter()
        .find(|event| event.name == "merge.done")
        .unwrap()
        .payload["commit"]
        .as_str()
        .unwrap()
        .to_string();

    // Main is now the first's merge commit. The second reads it and checks
    // the merge with it, and only then merges.
    second_world
        .git
        .set_merge_main(MergeMain::Merged(sha(&merged)));
    second_world.code_host.queue_base_heads(&[&merged, &merged]);
    assert_eq!(
        drive_with(
            &second_world,
            &merge_checked_for(&second_world, LEASE),
            second
        ),
        Outcome::Done
    );
    assert_eq!(merge_checks(&second_world).len(), 1);
    let ran_on: Vec<_> = second_world
        .store
        .jobs(second)
        .unwrap()
        .iter()
        .filter(|job| job.kind == JobKind::Check)
        .map(|job| job.commit.clone())
        .collect();
    assert_eq!(ran_on, [Some(sha("c1")), Some(sha(&merged))]);
    assert_eq!(second_world.store.merge_lock_holder(&repo).unwrap(), None);
    let _ = std::fs::remove_dir_all(second_world.passes.clone());
}

/// t-473 (D-473-3): the keeper finds the lock gone while the merge call is
/// in flight and tells the merge thread, which aborts the call: nothing
/// merges, the pass waits on the lock, and its next pass merges.
#[test]
fn a_merge_call_is_aborted_when_the_keeper_loses_the_lock() {
    const LEASE: Duration = Duration::from_millis(150);
    let (world, _) = file_world("keeper-lost");
    let db = world.passes.join("yard.db");
    let ticket = world.ticket(TicketKind::Task, &[]);
    let repo = repo_of(&world, ticket);
    {
        let (db, repo) = (db.clone(), repo.clone());
        world.code_host.lose_lock_in_next_merge(move || {
            // The lock row goes, as a lost write or a rival's take would
            // leave it; the keeper's next tick finds it so, and the call
            // waits for that.
            rusqlite::Connection::open(&db)
                .unwrap()
                .execute("DELETE FROM merge_locks WHERE repo = ?1", [&repo])
                .unwrap();
        });
    }

    let outcome = drive_with(&world, &merge_checked_for(&world, LEASE), ticket);

    assert!(waits_on_merge_lock(&outcome, &repo, ticket), "{outcome:?}");
    assert!(!world.record(ticket).contains(&"merge.done".to_string()));
    assert!(!world.record(ticket).contains(&"merge.refused".to_string()));
    assert_eq!(world.store.merge_lock_holder(&repo).unwrap(), None);

    assert_eq!(
        drive_with(&world, &merge_checked_for(&world, LEASE), ticket),
        Outcome::Done
    );
    assert!(world.record(ticket).contains(&"merge.done".to_string()));
}

/// t-473 (D-473-5): a keeper whose renewals fail makes the merge step refuse
/// to call GitHub's merge, though the lease is still live: nothing merges,
/// the pass waits on the lock, and its next pass merges. The writes fail
/// from inside the merge call, which waits until the keeper has found it.
#[test]
fn a_merge_step_whose_keeper_failed_does_not_call_merge() {
    const LEASE: Duration = Duration::from_millis(150);
    let (world, _) = file_world("keeper-failed");
    let db = world.passes.join("yard.db");
    let ticket = world.ticket(TicketKind::Task, &[]);
    let repo = repo_of(&world, ticket);
    world.code_host.lose_lock_in_next_merge(move || {
        rusqlite::Connection::open(&db)
            .unwrap()
            .execute_batch(
                "CREATE TRIGGER keeper_fails BEFORE UPDATE ON merge_locks
                 BEGIN SELECT RAISE(ABORT, 'no write'); END",
            )
            .unwrap();
    });

    let outcome = drive_with(&world, &merge_checked_for(&world, LEASE), ticket);

    assert!(waits_on_merge_lock(&outcome, &repo, ticket), "{outcome:?}");
    let record = world.record(ticket);
    assert!(!record.contains(&"merge.done".to_string()), "{record:?}");
    assert!(!record.contains(&"merge.refused".to_string()));
    assert_eq!(world.store.merge_lock_holder(&repo).unwrap(), None);

    rusqlite::Connection::open(world.passes.join("yard.db"))
        .unwrap()
        .execute_batch("DROP TRIGGER keeper_fails")
        .unwrap();
    assert_eq!(
        drive_with(&world, &merge_checked_for(&world, LEASE), ticket),
        Outcome::Done
    );
    assert!(world.record(ticket).contains(&"merge.done".to_string()));
}

/// t-473: a holder that dies leaves its lock to its lease, which frees it.
#[test]
fn a_merge_lock_whose_holder_died_is_free_when_its_lease_ends() {
    let world = World::new();
    let dead = world.ticket(TicketKind::Task, &[]);
    let ticket = world.ticket(TicketKind::Task, &[]);
    let repo = repo_of(&world, ticket);
    world
        .store
        .take_merge_lock(&repo, dead, "lane-b", MERGE_LOCK)
        .unwrap();
    let outcome = drive_with(&world, &merge_checked(&world), ticket);
    assert!(waits_on_merge_lock(&outcome, &repo, dead), "{outcome:?}");

    world.clock.advance(MERGE_LOCK + Duration::from_secs(1));

    assert_eq!(
        drive_with(&world, &merge_checked(&world), ticket),
        Outcome::Done
    );
    assert_eq!(merge_checks(&world).len(), 1);
}

/// t-473: a lock on another repo holds no merge here.
#[test]
fn tickets_in_two_repos_do_not_wait_on_each_others_merge_lock() {
    let world = World::new();
    let other = world.ticket(TicketKind::Task, &[]);
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .store
        .take_merge_lock("example/elsewhere", other, "lane-b", MERGE_LOCK)
        .unwrap();

    assert_eq!(
        drive_with(&world, &merge_checked(&world), ticket),
        Outcome::Done
    );
    assert_eq!(merge_checks(&world).len(), 1);
}

/// t-473: a pass whose lease ran out during its check does not merge: it
/// takes its turn again, and merges on that turn.
#[test]
fn a_merge_check_that_outlives_its_merge_lock_does_not_merge() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let repo = repo_of(&world, ticket);
    // The local check, then the merge check: the second outlives the lease.
    for _ in 0..2 {
        let clock = world.clock.clone();
        world.jobs.on_start(JobKind::Check, move |_| {
            clock.advance(MERGE_LOCK + Duration::from_secs(1))
        });
    }

    let outcome = drive_with(&world, &merge_checked(&world), ticket);
    assert!(waits_on_merge_lock(&outcome, &repo, ticket), "{outcome:?}");
    assert!(!world.record(ticket).contains(&"merge.done".to_string()));
    assert_eq!(merge_checks(&world).len(), 1);

    assert_eq!(
        drive_with(&world, &merge_checked(&world), ticket),
        Outcome::Done
    );
    // Main did not move, so the merge checked is the same commit and the
    // check that passed on it answers again; a moved main is a new commit
    // and a fresh check.
    assert_eq!(merge_checks(&world).len(), 1);
    assert!(world.record(ticket).contains(&"merge.done".to_string()));
}

/// t-473: with no `merge_check` the merge step takes no lock.
#[test]
fn with_no_merge_check_the_merge_step_takes_no_lock() {
    let world = World::new();
    let other = world.ticket(TicketKind::Task, &[]);
    let ticket = world.ticket(TicketKind::Task, &[]);
    let repo = repo_of(&world, ticket);
    world
        .store
        .take_merge_lock(&repo, other, "lane-b", MERGE_LOCK)
        .unwrap();

    assert_eq!(drive(&world, ticket), Outcome::Done);
}

#[test]
fn with_no_merge_check_the_merge_step_runs_none() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    main_moves_before_the_merge(&world, MergeMain::Merged(sha("m1")));

    assert_eq!(drive(&world, ticket), Outcome::Done);

    assert!(merge_checks(&world).is_empty());
    assert_eq!(jobs_of(&world, JobKind::Check).len(), 1);
    assert!(world.record(ticket).contains(&"merge.done".to_string()));
}

#[test]
fn a_base_that_moves_while_the_merge_check_runs_waits_instead_of_merging() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    main_moves_before_the_merge(&world, MergeMain::Merged(sha("m1")));
    // Main read as b1 before the check and b2 after it.
    world.code_host.queue_base_heads(&["b1", "b2"]);

    let outcome = drive_with(&world, &merge_checked(&world), ticket);

    assert!(matches!(outcome, Outcome::Wait { .. }), "{outcome:?}");
    let record = world.record(ticket);
    assert!(record.contains(&"merge.refused".to_string()), "{record:?}");
    assert!(!record.contains(&"merge.done".to_string()));
    // The base is re-read right before the merge call, after the status post.
    assert!(!world.code_host.statuses().is_empty());
}

/// The merge step writes the PR's title and body before it first reads the
/// base, so a base that moves during those writes is still seen by the
/// merge-time reads.
#[test]
fn the_merge_step_writes_the_pr_before_it_reads_the_base() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);

    let outcome = drive_with(&world, &merge_checked(&world), ticket);

    assert_eq!(outcome, Outcome::Done);
    let order = world.code_host.write_and_base_order();
    let first_base = order.iter().position(|call| *call == "base").unwrap();
    assert!(
        !order[first_base..].contains(&"write"),
        "a PR write came after a base read: {order:?}"
    );
    assert!(order[..first_base].contains(&"write"), "{order:?}");
}

/// Hold `ticket`'s merge, by flywheel, as the CLI does.
fn hold_merge(world: &World, ticket: TicketId) {
    world
        .store
        .set_merge_hold(ticket, true, "flywheel", Some("measure first"))
        .unwrap();
}

/// The wait a merge hold set by `hold_merge` shows.
fn merge_held() -> Outcome {
    Outcome::Wait {
        step: Step::Merge,
        on: Wait::MergeHeld("held by flywheel: measure first".to_string()),
    }
}

/// D-252-1: a hold set while the merge check runs is read again before the
/// merge call, so the ticket waits instead of merging.
#[test]
fn a_hold_set_while_the_merge_check_runs_stops_the_merge() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    main_moves_before_the_merge(&world, MergeMain::Merged(sha("m1")));
    world.code_host.queue_base_heads(&["b1", "b1"]);
    // The first check job is the ticket's own; the second is the merge check.
    let checks = Cell::new(0);
    let started = |kind| {
        if kind == JobKind::Check {
            checks.set(checks.get() + 1);
            if checks.get() == 2 {
                hold_merge(&world, ticket);
            }
        }
        Ok(())
    };
    let jobs = Hooked {
        inner: &world.jobs,
        started: &started,
        wait: &|| Ok(()),
    };
    let mut conductor = world.conductor_over("lane-a", &jobs);
    let repo = conductor.repo_mut();
    repo.merge_check = Some("scripts/merge-check.sh".to_string());
    repo.migrations = None;
    repo.generated = Vec::new();

    assert_eq!(drive_with(&world, &conductor, ticket), merge_held());

    assert_eq!(checks.get(), 2);
    assert!(!world.record(ticket).contains(&"merge.done".to_string()));
}

/// A hold set while the merge call runs is refused, not passed by the merge:
/// the hold command never succeeds on a ticket the pass then merges. Once the
/// call has ended without a merge, a hold is set and the next pass waits.
#[test]
fn a_hold_set_during_the_merge_call_is_refused() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let refused = Cell::new(false);
    let try_hold = || {
        let result = world
            .store
            .set_merge_hold(ticket, true, "flywheel", Some("measure first"));
        refused.set(result.is_err());
    };
    let github = Limited {
        inner: &world.code_host,
        on_open: Cell::new(false),
        on_read: Cell::new(false),
        after_read: &|| {},
        before_open: &|| {},
        before_merge: &try_hold,
        refusals: Cell::new(1),
        runs_down: Cell::new(false),
    };
    let conductor = Conductor {
        code_host: &github,
        ..world.conductor("lane-a")
    };

    let outcome = drive_with(&world, &conductor, ticket);
    assert!(
        matches!(
            outcome,
            Outcome::Wait {
                on: Wait::MergeRefused(_),
                ..
            }
        ),
        "{outcome:?}"
    );
    assert!(refused.get(), "the hold was set during the merge call");
    assert_eq!(world.store.merge_hold(ticket).unwrap(), None);

    // The call ended: the hold is set now and holds the next pass.
    hold_merge(&world, ticket);
    assert_eq!(drive(&world, ticket), merge_held());
}

/// D-252-2: a merge call that outlasts its lease is still under way when
/// another holder claims the ticket (`yard claim` is not the dispatcher), so
/// a hold set then is refused too, not passed by the merge.
#[test]
fn a_hold_is_refused_after_a_reclaim_inside_the_merge_call() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let (refused, fired) = (Cell::new(false), Cell::new(false));
    let reclaim_then_hold = || {
        fired.set(true);
        world.clock.advance(Duration::from_secs(24 * 60 * 60));
        world
            .store
            .claim(ticket, "lane-b", Duration::from_secs(60))
            .unwrap();
        let result = world
            .store
            .set_merge_hold(ticket, true, "flywheel", Some("measure first"));
        refused.set(result.is_err());
    };
    let github = Limited {
        inner: &world.code_host,
        on_open: Cell::new(false),
        on_read: Cell::new(false),
        after_read: &|| {},
        before_open: &|| {},
        before_merge: &reclaim_then_hold,
        refusals: Cell::new(1),
        runs_down: Cell::new(false),
    };
    let conductor = Conductor {
        code_host: &github,
        ..world.conductor("lane-a")
    };

    // The pass that lost its claim ends in an error once the call returns.
    for _ in 0..10 {
        let _ = conductor.run(ticket);
        if fired.get() {
            break;
        }
        let green = FakeCodeHost::snapshot(&sha("c1"), CheckState::Passed);
        world.code_host.set_pr(PrNumber(1), green).unwrap();
    }
    assert!(fired.get(), "the merge call ran");
    assert!(refused.get(), "the hold was set during the merge call");
    assert_eq!(world.store.merge_hold(ticket).unwrap(), None);
}

/// D-252-1: the hold is the reason a ticket shows when a check is pending at
/// merge too, and once GitHub has refused the merge as often as it may.
#[test]
fn a_merge_hold_shows_over_a_pending_check_and_over_exhausted_refusals() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    hold_merge(&world, ticket);
    assert_eq!(drive(&world, ticket), merge_held());

    // A check turns pending after review: without the hold, a CI wait.
    let pending = FakeCodeHost::snapshot(&sha("c1"), CheckState::Pending);
    world.code_host.set_pr(PrNumber(1), pending).unwrap();
    assert_eq!(world.run(ticket).outcome, merge_held());

    // The PR read shows a head the record did not push, or no checks yet:
    // each is a wait at merge, and the hold shows over it.
    let stale = FakeCodeHost::snapshot(&sha("c0"), CheckState::Passed);
    world.code_host.set_pr(PrNumber(1), stale).unwrap();
    assert_eq!(world.run(ticket).outcome, merge_held());
    let mut none = FakeCodeHost::snapshot(&sha("c1"), CheckState::Passed);
    none.checks.clear();
    world.code_host.set_pr(PrNumber(1), none).unwrap();
    assert_eq!(world.run(ticket).outcome, merge_held());

    // GitHub refused the merge as often as it will be asked: without the
    // hold, a park.
    let green = FakeCodeHost::snapshot(&sha("c1"), CheckState::Passed);
    world.code_host.set_pr(PrNumber(1), green).unwrap();
    for count in 1..=5 {
        let event = Event::MergeRefused {
            commit: sha("c1"),
            message: "Base branch was modified".to_string(),
            count,
        };
        append(&world, ticket, &event);
    }
    assert_eq!(world.run(ticket).outcome, merge_held());
    assert!(world.store.parks().unwrap().is_empty());
}

#[test]
fn with_the_base_still_the_merge_check_runs_once() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    main_moves_before_the_merge(&world, MergeMain::Merged(sha("m1")));
    world.code_host.queue_base_heads(&["b1", "b1"]);

    assert_eq!(
        drive_with(&world, &merge_checked(&world), ticket),
        Outcome::Done
    );

    assert_eq!(merge_checks(&world).len(), 1);
}

/// DECISION-mergerecheck-1: a merge check that passed leaves a receipt keyed
/// by the merge's tree, so the retry after main moved during the merge call
/// checks the same tree by the receipt and runs no second merge check.
#[test]
fn a_merge_check_on_a_tree_it_passed_before_is_answered_by_its_receipt() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    main_moves_before_the_merge(&world, MergeMain::Merged(sha("m1")));
    world.git.set_parents("m1", &["head", "main1"]);
    world.code_host.queue_base_heads(&["b1", "b2"]);
    world.git.track_changes();
    world.jobs.use_check_command(Some(&CHECK));
    let started = |kind| {
        if matches!(kind, JobKind::Build | JobKind::Fix) {
            world.git.touch();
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
        ..merge_checked(&world)
    };

    let outcome = drive_with(&world, &conductor, ticket);
    assert!(matches!(outcome, Outcome::Wait { .. }), "{outcome:?}");
    assert_eq!(merge_checks(&world).len(), 1);

    // The base held still this time; git's merge gives the same tree.
    world.code_host.queue_base_heads(&["b2", "b2"]);
    world.git.set_merge_main(MergeMain::Merged(sha("m2")));
    world.git.set_parents("m2", &["head", "main1"]);
    world.git.set_tree("m2", "tree-m1");
    assert_eq!(drive_with(&world, &conductor, ticket), Outcome::Done);
    assert_eq!(merge_checks(&world).len(), 1, "the receipt answered it");
    assert!(world.record(ticket).contains(&"merge.done".to_string()));
}

/// The script's result depends on the head and main it merged: the same tree
/// from another main is checked again, as a pass the first main excused or
/// one the head's own copy of main made needless would not hold for it.
#[test]
fn a_merge_check_on_the_same_tree_from_another_main_runs_again() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    main_moves_before_the_merge(&world, MergeMain::Merged(sha("m1")));
    world.git.set_parents("m1", &["head", "main1"]);
    world.code_host.queue_base_heads(&["b1", "b2"]);
    world.git.track_changes();
    world.jobs.use_check_command(Some(&CHECK));
    let started = |kind| {
        if matches!(kind, JobKind::Build | JobKind::Fix) {
            world.git.touch();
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
        ..merge_checked(&world)
    };

    let outcome = drive_with(&world, &conductor, ticket);
    assert!(matches!(outcome, Outcome::Wait { .. }), "{outcome:?}");
    assert_eq!(merge_checks(&world).len(), 1);

    // The base held still this time; git's merge gives the same tree.
    world.code_host.queue_base_heads(&["b2", "b2"]);
    world.git.set_merge_main(MergeMain::Merged(sha("m2")));
    world.git.set_parents("m2", &["head", "main2"]);
    world.git.set_tree("m2", "tree-m1");
    assert_eq!(drive_with(&world, &conductor, ticket), Outcome::Done);
    assert_eq!(
        merge_checks(&world).len(),
        2,
        "another main is another check"
    );
    assert!(world.record(ticket).contains(&"merge.done".to_string()));
}

#[test]
fn a_merge_check_that_passes_on_the_merge_with_main_lets_the_pushed_head_merge() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    main_moves_before_the_merge(&world, MergeMain::Merged(sha("m1")));

    assert_eq!(
        drive_with(&world, &merge_checked(&world), ticket),
        Outcome::Done
    );

    let checks = merge_checks(&world);
    assert_eq!(checks.len(), 1);
    assert_eq!(
        checks[0]
            .command
            .as_ref()
            .map(|command| command.run.as_str()),
        Some("scripts/merge-check.sh")
    );
    let jobs = world.store.jobs(ticket).unwrap();
    let ran_on: Vec<_> = jobs
        .iter()
        .filter(|job| job.kind == JobKind::Check)
        .map(|job| job.commit.clone())
        .collect();
    assert_eq!(ran_on, [Some(sha("c1")), Some(sha("m1"))]);
    // The merge is of the pushed head; the merge with main was only checked.
    let record = world.record(ticket);
    assert!(!record.contains(&"wait_ci.merged_main_before_rerun".to_string()));
    assert!(!record.contains(&"merge_check.failed".to_string()));
    assert_eq!(world.git.pushed(), [sha("c1")]);
    assert_eq!(
        world.code_host.statuses(),
        [(sha("c1"), ReviewStatus::Approved)]
    );
}

/// The output of a merge check that finds two migrations with one version.
const SHARED_VERSION: &str = "migration version 202612071600 is in two files:\n  \
    src/store/migrations/202612071600_ticket_waits.sql\n  \
    src/store/migrations/202612071600_role_alerts.sql\n";

#[test]
fn a_merge_check_that_fails_on_the_merge_with_main_sends_the_build_back_with_its_output() {
    let world = World::publish_first();
    let ticket = world.ticket(TicketKind::Task, &[]);
    // The build's check passes, the merge check on the merge with main
    // fails, and after the repair both pass.
    world
        .jobs
        .script(JobKind::Check, JobState::Succeeded, JobOutput::None);
    world.jobs.script_text(
        JobKind::Check,
        JobState::Failed,
        local_failure(&[], &[]),
        SHARED_VERSION,
    );
    main_moves_before_the_merge(&world, MergeMain::Merged(sha("m1")));

    assert_eq!(
        drive_with(&world, &merge_checked(&world), ticket),
        Outcome::Done
    );

    let record = world.record(ticket);
    assert_eq!(
        from_ci_merge(&record, 6),
        [
            "wait_ci.merged_main_before_rerun",
            "merge_check.failed",
            "check.failed",
            "check.repaired",
            "check.done",
            "push.done"
        ]
    );
    let events = world.store.events(ticket).unwrap();
    let failed = events
        .iter()
        .find(|event| event.name == "merge_check.failed")
        .unwrap();
    assert_eq!(failed.payload["commit"], "m1");
    assert_eq!(failed.payload["base"], "m1");
    let output = failed.payload["output"].as_str().unwrap();
    assert!(output.contains("202612071600_ticket_waits.sql"), "{output}");
    assert!(output.contains("202612071600_role_alerts.sql"), "{output}");
    // The build is sent back once with the merge check's log as what failed.
    let builds = jobs_of(&world, JobKind::Build);
    assert_eq!(builds.len(), 2);
    let repair = builds[1].repair.as_ref().expect("a repair");
    assert!(repair.tests.is_empty());
    // The repaired head is checked, pushed, waits on CI and gets a scoped
    // verify before it merges, and the merge check runs on it too.
    assert_eq!(merge_checks(&world).len(), 2);
    assert_eq!(world.git.pushed(), [sha("c1"), sha("c2")]);
    let after = record
        .iter()
        .position(|name| name == "check.repaired")
        .unwrap();
    let rest = &record[after..];
    assert!(rest.contains(&"wait_ci.done".to_string()), "{rest:?}");
    assert!(rest.contains(&"verify.done".to_string()), "{rest:?}");
    assert!(!rest.contains(&"review.done".to_string()), "{rest:?}");
    assert!(rest.contains(&"merge.done".to_string()), "{rest:?}");
}

#[test]
fn a_merge_check_that_fails_again_after_its_repair_parks_job_failed() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let fail = || {
        world.jobs.script_text(
            JobKind::Check,
            JobState::Failed,
            local_failure(&[], &[]),
            SHARED_VERSION,
        )
    };
    let pass = || {
        world
            .jobs
            .script(JobKind::Check, JobState::Succeeded, JobOutput::None)
    };
    // Local check, merge check, local check after the repair, merge check.
    pass();
    fail();
    pass();
    fail();
    main_moves_before_the_merge(&world, MergeMain::Merged(sha("m1")));

    let Outcome::Park(report) = drive_with(&world, &merge_checked(&world), ticket) else {
        panic!("expected a park");
    };

    assert_eq!(report.reason, ParkReason::JobFailed);
    assert_eq!(report.step, Step::Merge);
    assert!(
        report.seen.contains("the merge check failed"),
        "{}",
        report.seen
    );
    assert!(
        report.seen.contains("202612071600_role_alerts.sql"),
        "{}",
        report.seen
    );
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 2);
    let record = world.record(ticket);
    let failures = record
        .iter()
        .filter(|name| *name == "merge_check.failed")
        .count();
    assert_eq!(failures, 2);
    assert!(!record.contains(&"merge.done".to_string()));
}

/// t-542: at the merge step, main's merge into the branch renumbers the
/// branch's migration after main's newest. The renumbered merge is the new
/// head: recorded with `migration.renumbered` and no `merge.resolved`, so
/// the reviews before it still count, then checked, pushed and merged, and
/// no merge check fails on the clash.
#[test]
fn a_merge_of_main_that_renumbers_a_migration_is_the_head_that_merges() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    main_moves_before_the_merge(&world, MergeMain::Merged(sha("m1")));
    world.git.set_renumber(vec![Renumber {
        from: "202612111000_widgets.sql".to_string(),
        to: "202612111101_widgets.sql".to_string(),
        files: vec!["src/store/migration_checks.rs".to_string()],
    }]);
    let mut conductor = merge_checked(&world);
    conductor.repo_mut().migrations = Some(Migrations {
        dir: "src/store/migrations".to_string(),
        version: VersionFormat::Minute,
    });
    let reviews_before = |record: &[String]| {
        let at = record.iter().position(|name| name == "wait_ci.merged_main");
        record[..at.expect("a merge of main")]
            .iter()
            .filter(|name| *name == "review.done")
            .count()
    };

    assert_eq!(drive_with(&world, &conductor, ticket), Outcome::Done);

    let record = world.record(ticket);
    let at = record
        .iter()
        .position(|name| name == "wait_ci.merged_main")
        .expect("the renumbered merge recorded");
    assert_eq!(record[at + 1], "migration.renumbered", "{record:?}");
    assert!(
        !record.contains(&"merge.resolved".to_string()),
        "{record:?}"
    );
    assert!(
        !record.contains(&"merge_check.failed".to_string()),
        "{record:?}"
    );
    let events = world.store.events(ticket).unwrap();
    let renumbered = events
        .iter()
        .find(|event| event.name == "migration.renumbered")
        .unwrap();
    let head = renumbered.payload["commit"].as_str().unwrap().to_string();
    assert_ne!(head, "m1");
    assert_eq!(renumbered.payload["from"], "202612111000_widgets.sql");
    assert_eq!(renumbered.payload["to"], "202612111101_widgets.sql");
    assert_eq!(
        renumbered.payload["files"],
        serde_json::json!(["src/store/migration_checks.rs"])
    );
    // The renumbered merge is what is pushed and merged, after its own
    // check and merge check; the merge with main is never checked unrenumbered.
    assert_eq!(world.git.pushed(), [sha("c1"), sha(&head)]);
    let checked: Vec<_> = world
        .store
        .jobs(ticket)
        .unwrap()
        .into_iter()
        .filter(|job| job.kind == JobKind::Check)
        .map(|job| job.commit)
        .collect();
    assert!(!checked.contains(&Some(sha("m1"))), "{checked:?}");
    assert!(checked.contains(&Some(sha(&head))), "{checked:?}");
    assert!(record.contains(&"merge.done".to_string()), "{record:?}");
    // No review ran again for the renumber.
    let reviews = record.iter().filter(|name| *name == "review.done").count();
    assert_eq!(reviews, reviews_before(&record), "{record:?}");
}

/// With no `migrations` set, a merge of main renumbers nothing.
#[test]
fn with_no_migrations_set_a_merge_of_main_renumbers_nothing() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    main_moves_before_the_merge(&world, MergeMain::Merged(sha("m1")));
    world.git.set_renumber(vec![Renumber {
        from: "202612111000_widgets.sql".to_string(),
        to: "202612111101_widgets.sql".to_string(),
        files: Vec::new(),
    }]);

    assert_eq!(
        drive_with(&world, &merge_checked(&world), ticket),
        Outcome::Done
    );

    assert_eq!(world.git.renumber_calls(), 0);
    assert!(
        !world
            .record(ticket)
            .contains(&"migration.renumbered".to_string())
    );
}

#[test]
fn a_merge_check_on_a_merge_with_main_that_conflicts_starts_the_merge_repair() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let conflict = MergeMain::Conflict {
        main: sha("main1"),
        paths: vec!["src/widget.rs".to_string()],
    };
    main_moves_before_the_merge(&world, conflict);

    let report = merge_checked(&world).run(ticket).unwrap();

    let record = world.record(ticket);
    assert!(
        record.contains(&"merge.repair_started".to_string()),
        "{record:?} {report:?}"
    );
    assert!(merge_checks(&world).is_empty());
}

#[test]
fn a_merge_check_killed_at_its_timeout_takes_the_failed_check_on_the_merge_repair() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .jobs
        .script(JobKind::Check, JobState::Succeeded, JobOutput::None);
    world.jobs.script_text(
        JobKind::Check,
        JobState::Failed,
        timed_out(&[], &["store::slow"], &[], false),
        SHARED_VERSION,
    );
    main_moves_before_the_merge(&world, MergeMain::Merged(sha("m1")));

    assert_eq!(
        drive_with(&world, &merge_checked(&world), ticket),
        Outcome::Done
    );

    let record = world.record(ticket);
    assert!(
        record.contains(&"merge_check.failed".to_string()),
        "{record:?}"
    );
    assert!(record.contains(&"check.repaired".to_string()), "{record:?}");
    let events = world.store.events(ticket).unwrap();
    let failed = events
        .iter()
        .find(|event| event.name == "check.failed")
        .unwrap();
    assert_eq!(failed.payload["running"][0], "store::slow");
    assert_eq!(jobs_of(&world, JobKind::Build).len(), 2);
}

/// Today's default pipeline written as config, with a formatter's check,
/// `format`, as a `command` node between the build and the check: its
/// `fail` goes to the repair. `RECEIPT` is the node's `receipt` line.
pub(super) const FORMAT_PIPELINE: &str = r#"
[pipeline.fmt]
rounds_node = "fix"

[pipeline.fmt.questions]
type = "job"
brief = "questions"
done = "diagnose"

[pipeline.fmt.diagnose]
type = "job"
brief = "diagnose"
when = "diagnose_first"
done = "build"

[pipeline.fmt.build]
type = "job"
brief = "build"
done = "format"

[pipeline.fmt.format]
type = "command"
run = "cargo fmt --check"
RECEIPT
pass = "check"
fail = "repair"

[pipeline.fmt.check]
type = "check"
pass = "publish"
fail = "repair"

[pipeline.fmt.repair]
type = "job"
brief = "repair"
limit = { park = 2, reason = "job_failed" }
done = "format"

[pipeline.fmt.publish]
type = "publish"
done = "wait_ci"

[pipeline.fmt.wait_ci]
type = "wait_ci"
pass = "code_review"

[pipeline.fmt.code_review]
type = "review"
kind = "code"
approved = "behaviour_review"
findings = "behaviour_review"

[pipeline.fmt.behaviour_review]
type = "review"
kind = "behaviour"
approved = "merge"
findings = "fix"

[pipeline.fmt.fix]
type = "job"
brief = "fix"
limit = { alert = 4, park = 6, reason = "round_limit" }
done = "format"

[pipeline.fmt.merge]
type = "merge"
"#;

/// The repo's pipelines: `fmt`, its `format` node with `receipt` set as
/// given.
pub(super) fn format_pipelines(receipt: bool) -> yard::conductor::pipeline_load::RepoPipelines {
    let text = FORMAT_PIPELINE.replace("RECEIPT", &format!("receipt = {receipt}"));
    yard::conductor::pipeline_load::RepoPipelines {
        loaded: yard::conductor::pipeline_load::load(&text).unwrap(),
        setting: Some(yard::conductor::pipeline_load::PipelineSetting::One(
            "fmt".to_string(),
        )),
    }
}

/// [`FORMAT_PIPELINE`] with its build node named `name`, brief kept.
pub(super) fn build_named(name: &str) -> yard::conductor::pipeline_load::RepoPipelines {
    let text = FORMAT_PIPELINE
        .replace("RECEIPT", "receipt = false")
        .replace("[pipeline.fmt.build]", &format!("[pipeline.fmt.{name}]"))
        .replace("done = \"build\"", &format!("done = \"{name}\""));
    yard::conductor::pipeline_load::RepoPipelines {
        loaded: yard::conductor::pipeline_load::load(&text).unwrap(),
        setting: Some(yard::conductor::pipeline_load::PipelineSetting::One(
            "fmt".to_string(),
        )),
    }
}

/// The node the ticket's record, up to its `build.done`, names as gone on
/// `pipelines`.
pub(super) fn gone_at_build(
    world: &World,
    ticket: TicketId,
    pipelines: &yard::conductor::pipeline_load::RepoPipelines,
) -> Option<String> {
    let mut events = Vec::new();
    for row in world.store.events(ticket).unwrap() {
        let done = row.name == "build.done";
        events.push(Event::from_row(&row).unwrap());
        if done {
            break;
        }
    }
    let facts = yard::conductor::Facts::fold(&events);
    pipelines.loaded.get("fmt").unwrap().gone(&facts)
}
