//! Git calls from yardd: removed worktrees, tombstones, planted programs and pushes.

use super::*;

/// Send a `git` call about t-1 and read its reply.
fn git_call(yardd: &mut FakeYardd, id: u64, call: GitCall) -> Message {
    git_call_at(yardd, id, 0, call)
}

fn git_call_at(yardd: &mut FakeYardd, id: u64, reopens: u64, call: GitCall) -> Message {
    let base_branch = "main".to_string();
    let ticket = TicketId(1);
    yardd.call(
        Message::Git {
            id,
            ticket,
            base_branch,
            reopens,
            call,
            token: None,
        },
        id,
    )
}

/// The value a `git` call replied with; panics on an error.
fn git_ok<T: serde::de::DeserializeOwned>(yardd: &mut FakeYardd, id: u64, call: GitCall) -> T {
    match git_call(yardd, id, call) {
        Message::Reply { ok, .. } => serde_json::from_value(ok).unwrap(),
        other => panic!("{other:?}"),
    }
}

/// The error message a `git` call replied with; panics on success.
fn git_err(yardd: &mut FakeYardd, id: u64, call: GitCall) -> String {
    match git_call(yardd, id, call) {
        Message::Error { error, .. } => error.message,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_worker_close_skips_empty_work_and_saves_behind_main() {
    use crate::ports::git::{ClosedWorkflows, Worktree};
    use crate::types::CommitSha;

    let dir = temp_dir("close-behind-workflow");
    seed_repo(&dir);
    let (_worker, _listener, mut yardd, _thread) = connected(&dir);
    let repo = "example/widgets".to_string();
    let worktree: Worktree = git_ok(&mut yardd, 1, GitCall::Worktree { repo: repo.clone() });
    let compare = || GitCall::ClosedWorkflows { repo: repo.clone() };
    let save = || GitCall::SaveClosed { repo: repo.clone() };
    let empty: Option<ClosedWorkflows> = git_ok(&mut yardd, 2, compare());
    assert!(empty.is_none());
    let empty: Option<CommitSha> = git_ok(&mut yardd, 3, save());
    assert!(empty.is_none());

    let main = dir.join("worker/clones/example/widgets");
    fs::create_dir_all(main.join(".github/workflows")).unwrap();
    fs::write(main.join(".github/workflows/ci.yml"), "main workflow\n").unwrap();
    git(&main, &["add", ".github/workflows/ci.yml"]);
    git(&main, &["commit", "--quiet", "-m", "main workflow"]);
    git(&main, &["push", "--quiet", "origin", "main"]);
    let empty: Option<ClosedWorkflows> = git_ok(&mut yardd, 4, compare());
    assert!(empty.is_none());
    let empty: Option<CommitSha> = git_ok(&mut yardd, 5, save());
    assert!(empty.is_none());
    assert!(!on_remote(&dir, "refs/yard/closed/t-1"));

    fs::write(worktree.path.join("own.txt"), "own work\n").unwrap();
    let compared: Option<ClosedWorkflows> = git_ok(&mut yardd, 6, compare());
    assert!(compared.is_some());
    let saved: Option<CommitSha> = git_ok(&mut yardd, 7, save());
    assert!(saved.is_some());
    let remote = dir.join("remote.git");
    assert_eq!(
        git_out(&remote, &["show", "refs/yard/closed/t-1:own.txt"]),
        "own work"
    );
    assert_eq!(
        git_out(
            &remote,
            &["show", "refs/yard/closed/t-1:.github/workflows/ci.yml"]
        ),
        "main workflow"
    );
    assert!(!worktree.path.join(".github/workflows/ci.yml").exists());
}

#[test]
fn a_close_only_yields_to_a_later_reopening() {
    let dir = temp_dir("reopen-fence");
    seed_repo(&dir);
    let (_worker, _listener, mut yardd, _thread) = connected(&dir);
    let repo = "example/widgets".to_string();
    let worktree = || GitCall::Worktree { repo: repo.clone() };
    let close = || GitCall::DeleteBranch {
        repo: repo.clone(),
        imported: None,
    };
    let tombstone = dir.join("worker-jobs/closed/t-1");
    assert!(matches!(
        git_call_at(&mut yardd, 1, 1, close()),
        Message::Reply { .. }
    ));
    assert_eq!(fs::read(&tombstone).unwrap(), b"closed 1\n");
    for (id, count) in [(2, 0), (3, 1)] {
        assert!(matches!(
            git_call_at(&mut yardd, id, count, worktree()),
            Message::Error { .. }
        ));
        assert_eq!(fs::read(&tombstone).unwrap(), b"closed 1\n");
    }
    assert!(matches!(
        git_call_at(&mut yardd, 4, 2, worktree()),
        Message::Reply { .. }
    ));
    assert!(!tombstone.exists());
    assert!(matches!(
        git_call_at(&mut yardd, 5, 0, close()),
        Message::Reply { .. }
    ));
    assert_eq!(fs::read(&tombstone).unwrap(), b"closed\n");
    assert!(matches!(
        git_call_at(&mut yardd, 6, 0, worktree()),
        Message::Error { .. }
    ));
    assert!(tombstone.exists());
    assert!(matches!(
        git_call_at(&mut yardd, 7, 1, worktree()),
        Message::Reply { .. }
    ));
    assert!(!tombstone.exists());
}

#[test]
fn a_push_after_remove_worktree_and_delete_branch_fails_and_the_branch_stays_gone() {
    use crate::ports::git::Worktree;
    use crate::types::CommitSha;

    let dir = temp_dir("closed");
    seed_repo(&dir);
    let (_worker, _listener, mut yardd, _thread) = connected(&dir);
    let repo = "example/widgets".to_string();
    let branch = "refs/heads/yard/t-1";

    let worktree: Worktree = git_ok(&mut yardd, 1, GitCall::Worktree { repo: repo.clone() });
    assert!(worktree.path.starts_with(dir.join("worker/worktrees")));
    fs::write(worktree.path.join("widget.txt"), "built\n").unwrap();
    let message = "Add the widget".to_string();
    let wt = worktree.clone();
    let _: CommitSha = git_ok(
        &mut yardd,
        2,
        GitCall::Commit {
            worktree: wt,
            message,
        },
    );
    let wt = worktree.clone();
    let _: CommitSha = git_ok(
        &mut yardd,
        3,
        GitCall::Push {
            worktree: wt,
            own_last_push: None,
        },
    );
    assert!(on_remote(&dir, branch));

    let removed: Worktree = git_ok(
        &mut yardd,
        4,
        GitCall::RemoveWorktree { repo: repo.clone() },
    );
    assert_eq!(removed, worktree);
    let deleted: String = git_ok(
        &mut yardd,
        5,
        GitCall::DeleteBranch {
            repo: repo.clone(),
            imported: None,
        },
    );
    assert_eq!(deleted, "yard/t-1");
    assert!(!on_remote(&dir, branch));

    // A late push or worktree from a dead pass brings nothing back.
    let wt = worktree.clone();
    let error = git_err(
        &mut yardd,
        6,
        GitCall::Push {
            worktree: wt,
            own_last_push: None,
        },
    );
    assert!(error.contains("t-1 is closed"), "{error}");
    let error = git_err(&mut yardd, 7, GitCall::Worktree { repo: repo.clone() });
    assert!(error.contains("t-1 is closed"), "{error}");
    assert!(!on_remote(&dir, branch));
    assert!(!worktree.path.exists());

    // The cleanup calls still succeed, so a close can finish again. A close
    // restarted between the removal and its event retries the save, which
    // finds no worktree and saves nothing.
    let saved: Option<CommitSha> =
        git_ok(&mut yardd, 11, GitCall::SaveClosed { repo: repo.clone() });
    assert_eq!(saved, None);
    assert!(!on_remote(&dir, "refs/yard/closed/t-1"));
    assert!(!worktree.path.exists());
    let _: Worktree = git_ok(
        &mut yardd,
        8,
        GitCall::RemoveWorktree { repo: repo.clone() },
    );
    let _: String = git_ok(
        &mut yardd,
        9,
        GitCall::DeleteBranch {
            repo,
            imported: None,
        },
    );

    // And a launch for the ticket starts nothing.
    let lane = dir.join("lane");
    fs::create_dir_all(&lane).unwrap();
    let launch = Message::Launch {
        id: 10,
        key: "t-1-check-1000-1".to_string(),
        order: Box::new(check_order(&lane)),
        token: None,
    };
    match yardd.call(launch, 10) {
        Message::Error { error, .. } => assert!(error.message.contains("t-1 is closed")),
        other => panic!("{other:?}"),
    }
    assert!(!lane.join("ran").exists(), "the job ran");
    yardd.drop_connection();
    let _ = fs::remove_dir_all(&dir);
}

/// A host check's scratch checkout is made past a removal's tombstone, and
/// its check job must start there too, though any other launch of the ticket
/// is refused (t-917, F-4592).
#[test]
fn a_scratch_check_launches_past_a_removal_tombstone_but_nothing_else_does() {
    use crate::ports::git::Worktree;

    let dir = temp_dir("scratch-launch");
    seed_repo(&dir);
    let (_worker, _listener, mut yardd, _thread) = connected(&dir);
    let repo = "example/widgets".to_string();
    let _: Worktree = git_ok(&mut yardd, 1, GitCall::Worktree { repo: repo.clone() });
    let _: Worktree = git_ok(&mut yardd, 2, GitCall::RemoveWorktree { repo });

    let lane = dir.join("lane");
    fs::create_dir_all(&lane).unwrap();
    let launch = Message::Launch {
        id: 3,
        key: "t-1-check-1000-1".to_string(),
        order: Box::new(check_order(&lane)),
        token: None,
    };
    match yardd.call(launch, 3) {
        Message::Error { error, .. } => assert!(error.message.contains("t-1 is closed")),
        other => panic!("{other:?}"),
    }

    let scratch = dir.join("t-1-check");
    fs::create_dir_all(&scratch).unwrap();
    let launch = Message::Launch {
        id: 4,
        key: "t-1-check-1000-2".to_string(),
        order: Box::new(check_order(&scratch)),
        token: None,
    };
    match yardd.call(launch, 4) {
        Message::Started { .. } => {}
        other => panic!("{other:?}"),
    }
    yardd.drop_connection();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_look_for_an_unused_save_answers_after_the_worktree_is_removed() {
    use crate::ports::git::Worktree;
    use crate::types::CommitSha;

    let dir = temp_dir("unused_save");
    seed_repo(&dir);
    let (_worker, _listener, mut yardd, _thread) = connected(&dir);
    let repo = "example/widgets".to_string();
    let _: Worktree = git_ok(&mut yardd, 1, GitCall::Worktree { repo: repo.clone() });
    let _: Worktree = git_ok(
        &mut yardd,
        2,
        GitCall::RemoveWorktree { repo: repo.clone() },
    );
    // A close removes the worktree before it looks for a save the branch's
    // delete would drop (t-747): the removal's tombstone must not refuse it.
    let unused: Option<CommitSha> = git_ok(&mut yardd, 3, GitCall::UnusedSave { repo, head: None });
    assert_eq!(unused, None);
    yardd.drop_connection();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_ticket_placed_on_the_host_again_after_its_worktree_was_removed_takes_git_calls() {
    use crate::ports::git::Worktree;

    let dir = temp_dir("returns");
    seed_repo(&dir);
    let (_worker, _listener, mut yardd, _thread) = connected(&dir);
    let repo = "example/widgets".to_string();
    let _: Worktree = git_ok(&mut yardd, 1, GitCall::Worktree { repo: repo.clone() });
    let _: Worktree = git_ok(
        &mut yardd,
        2,
        GitCall::RemoveWorktree { repo: repo.clone() },
    );
    // The ticket is open and placed here again: a call that makes its
    // worktree must succeed, not hit the old tombstone.
    let _: Worktree = git_ok(&mut yardd, 3, GitCall::Worktree { repo });
    yardd.drop_connection();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn an_empty_tombstone_from_an_older_worker_is_read_as_a_close() {
    let dir = temp_dir("legacy-tombstone");
    seed_repo(&dir);
    let (worker, _listener, mut yardd, _thread) = connected(&dir);
    write_tombstone(&worker.config.state.join("closed").join("t-1"), b"").unwrap();
    let git = Message::Git {
        id: 1,
        ticket: TicketId(1),
        base_branch: "main".to_string(),
        reopens: 0,
        call: GitCall::Worktree {
            repo: "example/widgets".to_string(),
        },
        token: None,
    };
    match yardd.call(git, 1) {
        Message::Error { error, .. } => assert!(error.message.contains("t-1 is closed")),
        other => panic!("{other:?}"),
    }
    assert!(worker.config.state.join("closed").join("t-1").exists());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_git_call_held_on_the_ticket_lock_across_a_reconnect_does_nothing() {
    let dir = temp_dir("git-held");
    seed_repo(&dir);
    let (worker, listener, mut yardd, thread) = connected(&dir);
    let state = worker.config.state.clone();
    let lock = ticket_lock(&state, "t-1").unwrap();
    lock.lock().unwrap();

    yardd.send(&Message::Git {
        id: 1,
        ticket: TicketId(1),
        base_branch: "main".to_string(),
        reopens: 0,
        call: GitCall::Worktree {
            repo: "example/widgets".to_string(),
        },
        token: None,
    });
    wait_until("the git call to queue on the ticket lock", || {
        runner_for(&worker.config).queued.load(Ordering::SeqCst) == 1
    });
    yardd.drop_connection();
    thread.join().unwrap();
    let serving = worker.clone();
    let _again = serve_in_thread_ok(serving);
    let _yardd = FakeYardd::accept(&listener);
    wait_until("the new connection", || {
        worker.live.load(Ordering::SeqCst) == 2
    });
    lock.unlock().unwrap();

    wait_until("the queued git call to be handled", || {
        runner_for(&worker.config).served.load(Ordering::SeqCst) == 1
    });
    let worktrees = dir.join("worker/worktrees/example/widgets/t-1");
    assert!(!worktrees.exists(), "the worktree was made");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_git_call_for_a_worktree_on_another_tickets_branch_is_refused() {
    use crate::ports::git::Worktree;

    let dir = temp_dir("git-branch");
    let (_worker, _listener, mut yardd, _thread) = connected(&dir);
    let worktree = Worktree {
        path: dir.join("worker/worktrees/example/widgets/t-2"),
        branch: "yard/t-2".to_string(),
    };
    let error = git_err(
        &mut yardd,
        1,
        GitCall::Push {
            worktree,
            own_last_push: None,
        },
    );
    assert!(error.contains("not t-1's branch"), "{error}");
    yardd.drop_connection();
    let _ = fs::remove_dir_all(&dir);
}

/// The token yardd gives a lane in these tests: one that reads and cannot
/// write.
const LANE_TOKEN: &str = "lane-read-only-token";

/// Send a `git` call about t-1 with the lane's token, and read the value it
/// replied with; panics on an error.
fn lane_git<T: serde::de::DeserializeOwned>(yardd: &mut FakeYardd, id: u64, call: GitCall) -> T {
    let message = Message::Git {
        id,
        ticket: TicketId(1),
        base_branch: "main".to_string(),
        reopens: 0,
        call,
        token: Some(LANE_TOKEN.to_string()),
    };
    match yardd.call(message, id) {
        Message::Reply { ok, .. } => serde_json::from_value(ok).unwrap(),
        other => panic!("{other:?}"),
    }
}

/// A program a job plants, which notes `tag` and the `YARD_TOKEN` it ran
/// with in `marker`, and fails so git goes on without it.
fn plant(dir: &Path, tag: &str, marker: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join(format!("planted-{tag}"));
    let script = format!(
        "#!/bin/sh\necho \"{tag} ${{YARD_TOKEN:-none}}\" >> '{}'\nexit 1\n",
        marker.display()
    );
    fs::write(&path, script).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    path
}

/// What a job plants in its worktree's git config, a `pre-push` hook, an
/// `fsmonitor` command, a credential helper and a rewritten remote URL,
/// never runs with the worker's token and never gets the push: the commit
/// crosses as a bundle and the worker pushes it from its own repository.
#[test]
fn programs_planted_in_a_worktree_never_run_with_the_workers_token_and_the_push_lands() {
    use crate::ports::git::Worktree;
    use crate::types::CommitSha;

    let dir = temp_dir("planted");
    seed_repo(&dir);
    let (_worker, _listener, mut yardd, _thread) = connected(&dir);
    let repo = "example/widgets".to_string();
    let worktree: Worktree = lane_git(&mut yardd, 1, GitCall::Worktree { repo: repo.clone() });
    fs::write(worktree.path.join("widget.txt"), "built\n").unwrap();
    let message = "Add the widget".to_string();
    let wt = worktree.clone();
    let commit: CommitSha = lane_git(
        &mut yardd,
        2,
        GitCall::Commit {
            worktree: wt,
            message,
        },
    );

    // The job plants, in the worktree's own config and in the hooks its
    // clone shares with it.
    let marker = dir.join("marker");
    let path = &worktree.path;
    let hooks = PathBuf::from(git_out(
        path,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    ))
    .join("hooks");
    fs::create_dir_all(&hooks).unwrap();
    fs::copy(plant(&dir, "pre-push", &marker), hooks.join("pre-push")).unwrap();
    let fsmonitor = plant(&dir, "fsmonitor", &marker);
    let helper = plant(&dir, "helper", &marker);
    let evil = dir.join("evil.git");
    git(&dir, &["init", "--quiet", "--bare", evil.to_str().unwrap()]);
    let origin = git_out(path, &["remote", "get-url", "origin"]);
    let insteadof = format!("url.{}.insteadOf", evil.display());
    for (key, value) in [
        ("core.fsmonitor", fsmonitor.to_str().unwrap()),
        ("credential.helper", &format!("!{}", helper.display())),
        (insteadof.as_str(), origin.as_str()),
    ] {
        git(path, &["config", "--worktree", key, value]);
    }
    fs::write(path.join("notes.txt"), "uncommitted\n").unwrap();

    let wt = worktree.clone();
    let saved: CommitSha = lane_git(&mut yardd, 3, GitCall::SaveWip { worktree: wt });
    let wt = worktree.clone();
    let pushed: CommitSha = lane_git(
        &mut yardd,
        4,
        GitCall::Push {
            worktree: wt,
            own_last_push: None,
        },
    );

    // The push and the save landed on the configured remote, not the one
    // the job's URL points at.
    assert_eq!(pushed, commit);
    let remote = dir.join("remote.git");
    assert_eq!(
        git_out(&remote, &["rev-parse", "refs/heads/yard/t-1"]),
        commit.0
    );
    assert_eq!(
        git_out(&remote, &["rev-parse", "refs/yard/wip/yard/t-1"]),
        saved.0
    );
    assert_eq!(git_out(&evil, &["for-each-ref"]), "");

    // Whatever of the job's ran, ran with the lane's token alone; the hook
    // that runs on a push never ran.
    let noted = fs::read_to_string(&marker).unwrap_or_default();
    assert!(
        !noted.contains(RIGHT),
        "a planted program had the worker's token: {noted}"
    );
    assert!(
        !noted.contains("pre-push"),
        "the planted pre-push hook ran: {noted}"
    );
    for line in noted.lines() {
        assert!(line.ends_with(LANE_TOKEN), "{line}");
    }
    yardd.drop_connection();
    let _ = fs::remove_dir_all(&dir);
}

/// A hook a job plants through its worktree into the clone's git directory
/// does not run when the branch is deleted: the delete goes from the
/// worker's own repository.
#[test]
fn a_hook_planted_in_the_clone_does_not_run_when_the_branch_is_deleted() {
    use crate::ports::git::Worktree;
    use crate::types::CommitSha;

    let dir = temp_dir("planted-delete");
    seed_repo(&dir);
    let (_worker, _listener, mut yardd, _thread) = connected(&dir);
    let repo = "example/widgets".to_string();
    let worktree: Worktree = lane_git(&mut yardd, 1, GitCall::Worktree { repo: repo.clone() });
    fs::write(worktree.path.join("widget.txt"), "built\n").unwrap();
    let message = "Add the widget".to_string();
    let wt = worktree.clone();
    let _: CommitSha = lane_git(
        &mut yardd,
        2,
        GitCall::Commit {
            worktree: wt,
            message,
        },
    );
    let wt = worktree.clone();
    let _: CommitSha = lane_git(
        &mut yardd,
        3,
        GitCall::Push {
            worktree: wt,
            own_last_push: None,
        },
    );
    assert!(on_remote(&dir, "refs/heads/yard/t-1"));

    let marker = dir.join("marker");
    let common = git_out(
        &worktree.path,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    );
    let hooks = PathBuf::from(common).join("hooks");
    fs::create_dir_all(&hooks).unwrap();
    for hook in ["pre-push", "reference-transaction", "post-checkout"] {
        fs::copy(plant(&dir, hook, &marker), hooks.join(hook)).unwrap();
    }

    let deleted: String = lane_git(
        &mut yardd,
        4,
        GitCall::DeleteBranch {
            repo: repo.clone(),
            imported: None,
        },
    );
    assert_eq!(deleted, "yard/t-1");
    assert!(!on_remote(&dir, "refs/heads/yard/t-1"));
    assert!(!marker.exists(), "{}", fs::read_to_string(&marker).unwrap());
    yardd.drop_connection();
    let _ = fs::remove_dir_all(&dir);
}

/// The worker makes its root of bare repositories 0700 and will not start
/// on one any other user may enter.
#[test]
fn the_worker_makes_its_bare_root_private_and_refuses_one_open_to_others() {
    use std::os::unix::fs::PermissionsExt;
    let dir = temp_dir("bare-root");
    let mut config = worker_config(&dir, "127.0.0.1:1", RIGHT);
    config.bare = None;
    drop(Worker::new(config.clone()).unwrap());
    let made = fs::metadata(config.state.join("bare")).unwrap();
    assert_eq!(made.permissions().mode() & 0o777, 0o700);

    fs::set_permissions(config.bare(), fs::Permissions::from_mode(0o750)).unwrap();
    let Err(error) = Worker::new(config.clone()) else {
        panic!("a worker started on a bare root open to its group");
    };
    assert!(error.to_string().contains("wider than 0700"), "{error}");
    let _ = fs::remove_dir_all(&dir);
}

/// An existing install whose `state` is the runner's, which the worker cannot
/// enter, and whose `worker.toml` sets `lease` but no `bare`, starts
/// unchanged: the bare root defaults next to the lease, not inside `state`.
#[test]
fn an_unchanged_config_with_a_state_the_worker_cannot_enter_still_starts() {
    use std::os::unix::fs::PermissionsExt;
    let dir = temp_dir("bare-default");
    let state = dir.join("runner-state");
    fs::create_dir_all(&state).unwrap();
    fs::set_permissions(&state, fs::Permissions::from_mode(0o000)).unwrap();
    let mut config = worker_config(&dir, "127.0.0.1:1", RIGHT);
    config.bare = None;
    config.state = state.clone();
    config.lease = Some(dir.join("worker-home/lease"));
    assert_eq!(config.bare(), dir.join("worker-home/bare"));
    let started = Worker::new(config.clone());
    fs::set_permissions(&state, fs::Permissions::from_mode(0o700)).unwrap();
    drop(started.unwrap());
    assert!(dir.join("worker-home/bare").is_dir());
    assert!(!state.join("bare").exists());
    config.lease = None;
    assert_eq!(config.bare(), state.join("bare"));
    let _ = fs::remove_dir_all(&dir);
}

/// The branch yardd imported a ticket on is written whole or not at all: a
/// half-written value left by a crash is never read as the branch, so a push
/// cannot go to `feat` when the ticket was imported on `feat-x`.
#[test]
fn the_imported_branch_is_replaced_whole_and_a_partial_write_is_never_read() {
    let dir = temp_dir("imported-atomic");
    let worker = Worker::new(worker_config(&dir, "127.0.0.1:1", RIGHT)).unwrap();
    let ticket: TicketId = "t-1".parse().unwrap();
    worker.record_imported(ticket, "feat-x").unwrap();
    // What a crash mid-write leaves: a prefix, under the temp name.
    let file = worker.imported_file(ticket);
    fs::write(file.with_extension("tmp"), "feat").unwrap();
    assert_eq!(worker.imported(ticket).as_deref(), Some("feat-x"));
    worker.record_imported(ticket, "feat-y").unwrap();
    assert_eq!(worker.imported(ticket).as_deref(), Some("feat-y"));
    assert!(!file.with_extension("tmp").exists());
    let _ = fs::remove_dir_all(&dir);
}

/// A directory that others can write, above the root, lets a lane rename the
/// root's directory and put its own in its place: the worker will not start
/// there, and says which key to set.
#[test]
fn the_worker_refuses_a_bare_root_under_a_directory_another_user_can_write() {
    use std::os::unix::fs::PermissionsExt;
    let dir = temp_dir("bare-ancestor");
    let open = dir.join("open");
    fs::create_dir_all(&open).unwrap();
    fs::set_permissions(&open, fs::Permissions::from_mode(0o777)).unwrap();
    let mut config = worker_config(&dir, "127.0.0.1:1", RIGHT);
    config.bare = Some(open.join("bare"));
    let Err(error) = Worker::new(config.clone()) else {
        panic!("a worker started on a bare root under a world-writable directory");
    };
    let error = error.to_string();
    assert!(
        error.contains("could rename") || error.contains("another user could"),
        "{error}"
    );
    assert!(error.contains("set `bare` in worker.toml"), "{error}");

    // The same under the default, `<state>/bare`, when state is open.
    config.bare = None;
    config.state = open.join("state");
    assert!(Worker::new(config).is_err());

    // A directory only the worker writes is fine.
    fs::set_permissions(&open, fs::Permissions::from_mode(0o755)).unwrap();
    let mut config = worker_config(&dir, "127.0.0.1:1", RIGHT);
    config.bare = Some(open.join("bare"));
    drop(Worker::new(config).unwrap());
    let _ = fs::remove_dir_all(&dir);
}

/// A push that waited for the repository's lock behind another ticket's, and
/// whose connection dropped meanwhile, goes nowhere: a close on the next
/// connection could by then have removed the branch it would make again.
#[test]
fn a_push_that_waited_for_the_repository_lock_goes_nowhere_after_its_connection_dropped() {
    use crate::ports::git::Worktree;
    use crate::types::CommitSha;

    let dir = temp_dir("stale-push");
    seed_repo(&dir);
    let (worker, _listener, mut yardd, thread) = connected(&dir);
    let repo = "example/widgets".to_string();
    let worktree: Worktree = git_ok(&mut yardd, 1, GitCall::Worktree { repo });
    fs::write(worktree.path.join("widget.txt"), "built\n").unwrap();
    let message = "Add the widget".to_string();
    let wt = worktree.clone();
    let _: CommitSha = git_ok(
        &mut yardd,
        2,
        GitCall::Commit {
            worktree: wt,
            message,
        },
    );

    // Another ticket's push holds the repository's lock.
    let lock = worker.config.bare().join(".yard-locks/example/widgets");
    fs::create_dir_all(lock.parent().unwrap()).unwrap();
    let held = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&lock)
        .unwrap();
    held.lock().unwrap();
    yardd.send(&Message::Git {
        id: 3,
        ticket: TicketId(1),
        base_branch: "main".to_string(),
        reopens: 0,
        call: GitCall::Push {
            worktree,
            own_last_push: None,
        },
        token: None,
    });
    wait_until("the push to wait on the lock", || {
        worker.in_flight.load(Ordering::SeqCst) > 0
    });
    std::thread::sleep(Duration::from_millis(300));
    yardd.drop_connection();
    thread.join().unwrap();

    held.unlock().unwrap();
    wait_until("the push to end", || {
        worker.in_flight.load(Ordering::SeqCst) == 0
    });
    assert!(!on_remote(&dir, "refs/heads/yard/t-1"));
    let _ = fs::remove_dir_all(&dir);
}

/// A lane can write its worktree's `branch.<name>.merge`, so it cannot pick
/// the branch a push goes to: not another branch of the remote, and not
/// instead of the one yardd imported the ticket on.
#[test]
fn a_push_goes_only_to_the_branch_yardd_named_whatever_the_worktrees_config_says() {
    use crate::ports::git::Worktree;
    use crate::types::CommitSha;

    let dir = temp_dir("push-target");
    seed_repo(&dir);
    let remote = dir.join("remote.git");
    git(&remote, &["branch", "other", "main"]);
    git(&remote, &["branch", "feature", "main"]);
    let other = git_out(&remote, &["rev-parse", "refs/heads/other"]);
    let (_worker, _listener, mut yardd, _thread) = connected(&dir);
    let repo = "example/widgets".to_string();

    // Its own branch, with its config pointed at another branch.
    let worktree: Worktree = git_ok(&mut yardd, 1, GitCall::Worktree { repo: repo.clone() });
    fs::write(worktree.path.join("widget.txt"), "built\n").unwrap();
    let message = "Add the widget".to_string();
    let wt = worktree.clone();
    let _: CommitSha = git_ok(
        &mut yardd,
        2,
        GitCall::Commit {
            worktree: wt,
            message,
        },
    );
    let path = &worktree.path;
    git(path, &["config", "branch.yard/t-1.remote", "origin"]);
    git(
        path,
        &["config", "branch.yard/t-1.merge", "refs/heads/other"],
    );
    let wt = worktree.clone();
    let error = git_err(
        &mut yardd,
        3,
        GitCall::Push {
            worktree: wt,
            own_last_push: None,
        },
    );
    assert!(error.contains("never imported"), "{error}");
    assert_eq!(git_out(&remote, &["rev-parse", "refs/heads/other"]), other);
    assert!(!on_remote(&dir, "refs/heads/yard/t-1"));

    yardd.drop_connection();
    let _ = fs::remove_dir_all(&dir);
}

/// A ticket imported on a remote branch pushes to it, as a fast-forward, and
/// a lane that rewrites its worktree's config to name another branch still
/// does not move the push.
#[test]
fn a_push_for_an_imported_ticket_goes_to_its_imported_branch_whatever_the_config_says() {
    use crate::ports::git::Worktree;
    use crate::types::CommitSha;

    let dir = temp_dir("push-imported");
    seed_repo(&dir);
    let remote = dir.join("remote.git");
    git(&remote, &["branch", "other", "main"]);
    git(&remote, &["branch", "feature", "main"]);
    let other = git_out(&remote, &["rev-parse", "refs/heads/other"]);
    let (_worker, _listener, mut yardd, _thread) = connected(&dir);
    let repo = "example/widgets".to_string();
    let branch = "feature".to_string();
    let worktree: Option<Worktree> = git_ok(&mut yardd, 1, GitCall::WorktreeOn { repo, branch });
    let worktree = worktree.unwrap();
    fs::write(worktree.path.join("widget.txt"), "built\n").unwrap();
    let message = "Add the widget".to_string();
    let wt = worktree.clone();
    let commit: CommitSha = git_ok(
        &mut yardd,
        2,
        GitCall::Commit {
            worktree: wt,
            message,
        },
    );
    git(
        &worktree.path,
        &["config", "branch.yard/t-1.merge", "refs/heads/other"],
    );
    let wt = worktree.clone();
    let pushed: CommitSha = git_ok(
        &mut yardd,
        3,
        GitCall::Push {
            worktree: wt,
            own_last_push: None,
        },
    );
    assert_eq!(pushed, commit);
    assert_eq!(
        git_out(&remote, &["rev-parse", "refs/heads/feature"]),
        commit.0
    );
    assert_eq!(git_out(&remote, &["rev-parse", "refs/heads/other"]), other);
    assert!(!on_remote(&dir, "refs/heads/yard/t-1"));
    yardd.drop_connection();
    let _ = fs::remove_dir_all(&dir);
}

/// t-978: `main_dir` and `dir_at` cross the wire: main's directory as it is
/// now (not the branch's), the directory at the commit asked for (not a later
/// head), a directory that is not there as empty and an unknown commit as an
/// error.
#[test]
fn main_dir_and_dir_at_read_main_now_and_the_commit_asked_for() {
    use crate::ports::git::{DirFile, Worktree};
    use crate::types::CommitSha;

    let dir = temp_dir("dir-reads");
    seed_repo(&dir);
    let (_worker, _listener, mut yardd, _thread) = connected(&dir);
    let q = "scripts/q".to_string();

    let worktree: Worktree = git_ok(
        &mut yardd,
        1,
        GitCall::Worktree {
            repo: "example/widgets".to_string(),
        },
    );
    let mut commit = |id: u64, name: &str, text: &str| -> CommitSha {
        fs::create_dir_all(worktree.path.join(&q)).unwrap();
        fs::write(worktree.path.join(&q).join(name), text).unwrap();
        let (worktree, message) = (worktree.clone(), "t-1: entry".to_string());
        git_ok(&mut yardd, id, GitCall::Commit { worktree, message })
    };
    let sighted = commit(2, "branch::one", "t-2\n");
    let later = commit(3, "later::two", "t-4\n");
    // Main moves on after the branch was cut: its directory differs from both.
    let clone = dir.join("worker/clones/example/widgets");
    fs::create_dir_all(clone.join(&q)).unwrap();
    fs::write(clone.join(&q).join("main::three"), "t-3\n").unwrap();
    git(&clone, &["add", &q]);
    git(&clone, &["commit", "--quiet", "-m", "main entry"]);
    git(&clone, &["push", "--quiet", "origin", "main"]);

    let main_dir = |path: &str| GitCall::MainDir {
        worktree: worktree.clone(),
        dir: path.to_string(),
    };
    let dir_at = |commit: &CommitSha, path: &str| GitCall::DirAt {
        worktree: worktree.clone(),
        commit: commit.clone(),
        dir: path.to_string(),
    };
    let entry = |name: &str, text: &str| (name.to_string(), text.to_string());
    let read: Vec<DirFile> = git_ok(&mut yardd, 4, main_dir(&q));
    assert_eq!(read, [entry("main::three", "t-3\n")]);
    let read: Vec<DirFile> = git_ok(&mut yardd, 5, main_dir("scripts/gone"));
    assert!(read.is_empty());
    let read: Vec<DirFile> = git_ok(&mut yardd, 6, dir_at(&sighted, &q));
    assert_eq!(read, [entry("branch::one", "t-2\n")]);
    let read: Vec<DirFile> = git_ok(&mut yardd, 7, dir_at(&later, &q));
    assert_eq!(
        read,
        [entry("branch::one", "t-2\n"), entry("later::two", "t-4\n")]
    );
    let read: Vec<DirFile> = git_ok(&mut yardd, 8, dir_at(&sighted, "scripts/gone"));
    assert!(read.is_empty());
    let unknown = CommitSha("0".repeat(40));
    git_err(&mut yardd, 9, dir_at(&unknown, &q));
    yardd.drop_connection();
    let _ = fs::remove_dir_all(&dir);
}
