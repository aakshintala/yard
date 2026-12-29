//! Edit jobs across a real worker and runner, with distinct service roots.
use super::*;
use crate::ports::git::{JobPush, Worktree};
use crate::worker::protocol::JobGitCall;

const REPO: &str = "example/widgets";

#[test]
fn plain_helper_runs_in_a_directory_named_like_a_job_worktree() {
    use crate::service::{Lanes, LiveLanes, tokens::LaneTokens};
    let lane = Lane::new("plain-helper-job-cwd", "true");
    let cwd = lane.dir.join("outside/job-42");
    fs::create_dir_all(&cwd).unwrap();
    let mut config = lane.config.clone();
    config.service.host = "lane-host".into();
    let lanes = LiveLanes {
        config: config.clone().into(),
        yard: yard_binary(),
        workers: lane.shared.workers.clone(),
        tokens: Default::default(),
        lane_tokens: LaneTokens::default(),
    };
    let jobs = lanes.activation_jobs().unwrap();
    let helper = crate::activations::run_caller_helper(
        &lane.store,
        &config,
        &*jobs,
        "owner",
        "model-a",
        "Edit widgets.",
        Some(&cwd),
        false,
    )
    .unwrap();
    wait_until("the helper to end", || {
        crate::activations::poll_caller_helpers(&lane.store, &*jobs).unwrap();
        lane.store.helper(helper.id).unwrap().state.is_some()
    });
    assert!(cwd.join("widget.txt").exists());
    assert!(
        !lane.state.join(&helper.key).join("order.json").exists(),
        "a plain helper stays in yardd's runner"
    );
}

#[test]
fn a_running_edit_helper_is_polled_and_killed_through_the_worker_with_no_token() {
    use crate::service::{Lanes, LiveLanes, tokens::LaneTokens};
    // Records its environment beside the worktree, then stays running.
    let harness =
        "#!/bin/sh\nhead -n 1 >/dev/null\nenv > ../env.new\nmv ../env.new ../env\nexec sleep 30\n";
    let lane = Lane::open("edit-helper-kill", "true", harness, false);
    let mut config = lane.config.clone();
    config.service.host = "lane-host".into();
    let lanes = LiveLanes {
        config: config.clone().into(),
        yard: yard_binary(),
        workers: lane.shared.workers.clone(),
        tokens: Default::default(),
        lane_tokens: LaneTokens::default(),
    };
    let helper = crate::activations::run_edit_helper(
        &lane.store,
        &config,
        &*lanes.activation_jobs().unwrap(),
        &*lanes.edit_git(REPO).unwrap(),
        "owner",
        "model-a",
        "Edit widgets.",
        &crate::activations::EditAsk {
            repo: REPO.into(),
            base: None,
            gate: None,
        },
    )
    .unwrap();
    let env = lane.dir.join(format!("worker/worktrees/{REPO}/env"));
    wait_until("the harness to start", || env.exists());
    let env = fs::read_to_string(env).unwrap();
    assert!(env.contains("YARD_DELEGATED=1\n"), "{env}");
    assert!(!env.contains("YARD_TOKEN="), "{env}");
    assert!(
        lane.state.join(&helper.key).join("order.json").exists(),
        "the job is the worker's, not yardd's"
    );
    let recovered = lanes.activation_jobs().unwrap();
    crate::activations::poll_caller_helpers(&lane.store, &*recovered).unwrap();
    assert_eq!(lane.store.helper(helper.id).unwrap().state, None);
    let killed =
        crate::activations::cancel_helper(&lane.store, &*recovered, helper.id, "owner", false)
            .unwrap();
    assert!(killed.cancelled());
    let handle = recovered.find(&helper.key).unwrap().unwrap();
    assert!(
        recovered
            .wait_for(&handle, std::time::Duration::from_secs(30))
            .unwrap()
            .is_some(),
        "the worker's job did not stop"
    );
}

#[test]
fn order_without_an_edit_field_is_not_an_edit() {
    let order = check_order(Path::new("/somewhere"));
    let mut value = serde_json::to_value(order).unwrap();
    value.as_object_mut().unwrap().remove("edit");
    let parsed: Order = serde_json::from_value(value).unwrap();
    assert!(!parsed.edit);
}

#[test]
fn edit_job_on_a_worker_backed_service_host_runs_and_finishes_through_remote_git() {
    use crate::service::{Lanes, LiveLanes, tokens::LaneTokens};
    let lane = Lane::new("edit-service-host", "true");
    let mut config = lane.config.clone();
    config.service.host = "lane-host".into();
    let lanes = LiveLanes {
        config: config.clone().into(),
        yard: yard_binary(),
        workers: lane.shared.workers.clone(),
        tokens: Default::default(),
        lane_tokens: LaneTokens::default(),
    };
    let jobs = lanes.activation_jobs().unwrap();
    let git = lanes.edit_git(REPO).unwrap();
    let helper = crate::activations::run_edit_helper(
        &lane.store,
        &config,
        &*jobs,
        &*git,
        "owner",
        "model-a",
        "Edit widgets.",
        &crate::activations::EditAsk {
            repo: REPO.into(),
            base: None,
            gate: None,
        },
    )
    .unwrap();
    let path = lane
        .dir
        .join(format!("worker/worktrees/{REPO}/job-{}", helper.id.0));
    assert!(path.exists());
    wait_until("the edit job to end", || {
        crate::activations::poll_caller_helpers(&lane.store, &*jobs).unwrap();
        lane.store.helper(helper.id).unwrap().state.is_some()
    });
    assert!(
        path.join("widget.txt").exists(),
        "the real runner started the harness in its worktree"
    );
    config.jobs.path = "/yardd-only-path".into();
    let expected_path = &lane.worker.config.path;
    assert_ne!(&config.jobs.path, expected_path);
    let edit = crate::store::EditJob {
        preparing: false,
        repo: REPO.into(),
        base: "main".into(),
        gate: Some(format!(
            "test -f widget.txt && test \"$YARD_DELEGATED\" = 1 && test -z \"$YARD_TOKEN\" && test \"$PATH\" = '{}' && echo passed",
            expected_path
        )),
        worktree: lane.dir.join("not-visible-to-yardd").display().to_string(),
    };
    let result =
        crate::activations::finish_edit(&lane.store, &config, &*git, helper.id, &edit).unwrap();
    assert_eq!(result.error, None);
    let gate = result.gate.as_ref().unwrap();
    assert!(gate.passed);
    assert_eq!(gate.tail, "passed");
    assert_eq!(result.branch, Some(format!("job/{}", helper.id.0)));
    assert!(result.head.is_some());
    assert!(on_remote(
        &lane.dir,
        &format!("refs/heads/job/{}", helper.id.0)
    ));
    assert!(!path.exists());
    // The upkeep retry selects the same adapter, not yardd's local clone.
    lanes
        .edit_git(REPO)
        .unwrap()
        .remove_job_worktree(REPO, helper.id.0)
        .unwrap();
}

/// Distinct roots must select the worker even when both test runners happen
/// to share an OS user. In production the worker's worktree is private to
/// its account, so launching through yardd fails before the model runs.
#[test]
fn edit_helper_executes_on_the_worker_that_owns_its_worktree() {
    use crate::service::{Lanes, LiveLanes, tokens::LaneTokens};
    let lane = Lane::new("edit-helper-runner-owner", "true");
    let mut config = lane.config.clone();
    config.service.host = "lane-host".into();
    let lanes = LiveLanes {
        config: config.clone().into(),
        yard: yard_binary(),
        workers: lane.shared.workers.clone(),
        tokens: Default::default(),
        lane_tokens: LaneTokens::default(),
    };
    let jobs = lanes.activation_jobs().unwrap();
    let git = lanes.edit_git(REPO).unwrap();
    let helper = crate::activations::run_edit_helper(
        &lane.store,
        &config,
        &*jobs,
        &*git,
        "owner",
        "model-a",
        "Edit widgets.",
        &crate::activations::EditAsk {
            repo: REPO.into(),
            base: None,
            gate: None,
        },
    )
    .unwrap();
    // Reconstruct the router as a new yardd would, rather than relying on
    // an adapter retained by the call that started the helper.
    let recovered = lanes.activation_jobs().unwrap();
    wait_until("the edit helper to end after router reconstruction", || {
        crate::activations::poll_caller_helpers(&lane.store, &*recovered).unwrap();
        lane.store.helper(helper.id).unwrap().state.is_some()
    });
    let worker_order = lane.state.join(&helper.key).join("order.json");
    assert!(
        worker_order.exists(),
        "edit helper ran in yardd's account instead of the worker owning its worktree; \
         worker execution record is missing"
    );
}

#[test]
fn remote_finish_records_failed_timed_out_and_missing_worktree_gates() {
    use crate::service::{Lanes, LiveLanes, tokens::LaneTokens};
    let lane = Lane::new("edit-service-gate-failures", "true");
    let mut config = lane.config.clone();
    config.service.host = "lane-host".into();
    let lanes = LiveLanes {
        config: config.clone().into(),
        yard: yard_binary(),
        workers: lane.shared.workers.clone(),
        tokens: Default::default(),
        lane_tokens: LaneTokens::default(),
    };
    let jobs = lanes.activation_jobs().unwrap();
    let git = lanes.edit_git(REPO).unwrap();
    for (command, missing, expected) in [
        ("echo failed; exit 1", false, "failed"),
        ("sleep 3", false, "the gate was stopped after 1s"),
        (
            "echo should-not-run",
            true,
            "the worktree is gone, so the gate did not run",
        ),
    ] {
        config.jobs.job_timeout_secs = 60;
        let helper = crate::activations::run_edit_helper(
            &lane.store,
            &config,
            &*jobs,
            &*git,
            "owner",
            "model-a",
            "Edit widgets.",
            &crate::activations::EditAsk {
                repo: REPO.into(),
                base: None,
                gate: None,
            },
        )
        .unwrap();
        let path = lane
            .dir
            .join(format!("worker/worktrees/{REPO}/job-{}", helper.id.0));
        wait_until("the edit job to end", || {
            crate::activations::poll_caller_helpers(&lane.store, &*jobs).unwrap();
            lane.store.helper(helper.id).unwrap().state.is_some()
        });
        if missing {
            fs::remove_dir_all(&path).unwrap();
        }
        config.jobs.job_timeout_secs = 1;
        let edit = crate::store::EditJob {
            preparing: false,
            repo: REPO.into(),
            base: "main".into(),
            gate: Some(command.into()),
            worktree: lane.dir.join("not-visible-to-yardd").display().to_string(),
        };
        let result =
            crate::activations::finish_edit(&lane.store, &config, &*git, helper.id, &edit).unwrap();
        let gate = result.gate.unwrap();
        assert!(!gate.passed, "{command}");
        assert!(gate.tail.contains(expected), "{command}: {}", gate.tail);
    }
}

#[test]
fn edit_cwd_accepts_a_symlinked_worktree_root() {
    use std::os::unix::fs::symlink;

    let dir = temp_dir("edit-symlink");
    let actual = dir.join("actual");
    let link = dir.join("linked");
    fs::create_dir_all(actual.join("example/widgets/job-42")).unwrap();
    symlink(&actual, &link).unwrap();
    let mut config = worker_config(&dir, "127.0.0.1:1", RIGHT);
    config.worktrees = link.clone();
    let runner = runner_for(&config);
    let mut order = check_order(&link.join("example/widgets/job-42"));
    order.kind = JobKind::Helper;
    order.edit = true;
    let result = runner.launch_if("t-1-helper-1000-1", &order, None, Instant::now(), || true);
    if let Err(error) = result {
        assert!(!error.to_string().contains("edit job cwd"), "{error}");
    }
}

#[test]
fn edit_job_runner_refuses_a_cwd_outside_its_worktree_root() {
    let dir = temp_dir("edit-cwd");
    seed_repo(&dir);
    let worker = Worker::new(worker_config(&dir, "127.0.0.1:1", RIGHT)).unwrap();
    let runner = runner_for(&worker.config);
    let cwd = dir.join("outside/job-42");
    fs::create_dir_all(&worker.config.worktrees).unwrap();
    fs::create_dir_all(&cwd).unwrap();
    let mut order = check_order(&cwd);
    order.kind = JobKind::Helper;
    order.edit = true;
    let error = runner
        .launch_if("t-1-helper-1000-1", &order, None, Instant::now(), || true)
        .err()
        .expect("an outside edit cwd must be refused");
    assert!(
        error
            .to_string()
            .contains("outside the runner's job-worktree root"),
        "{error}"
    );
}

fn call(yardd: &mut FakeYardd, job: i64, call: JobGitCall) -> Message {
    yardd.call(
        Message::JobGit {
            id: 1,
            job,
            base_branch: "main".into(),
            call,
            token: None,
        },
        1,
    )
}

fn ok<T: serde::de::DeserializeOwned>(yardd: &mut FakeYardd, job: i64, op: JobGitCall) -> T {
    match call(yardd, job, op) {
        Message::Reply { ok, .. } => serde_json::from_value(ok).unwrap(),
        other => panic!("{other:?}"),
    }
}

fn worktree(yardd: &mut FakeYardd, job: i64) -> Worktree {
    ok(
        yardd,
        job,
        JobGitCall::Worktree {
            repo: REPO.into(),
            base: "main".into(),
        },
    )
}

fn push() -> JobGitCall {
    JobGitCall::Push {
        repo: REPO.into(),
        base: "main".into(),
        message: "Edit widgets".into(),
    }
}

#[test]
fn edit_job_refuses_an_unfetchable_repo_before_making_a_worktree() {
    let dir = temp_dir("edit-unfetchable");
    seed_repo(&dir);
    let clone = dir.join("worker/clones/example/widgets");
    git(
        &clone,
        &[
            "remote",
            "set-url",
            "origin",
            "/nonexistent-yard-test-remote",
        ],
    );
    let (_worker, _listener, mut yardd, _thread) = connected(&dir);
    match call(
        &mut yardd,
        47,
        JobGitCall::Worktree {
            repo: REPO.into(),
            base: "main".into(),
        },
    ) {
        Message::Error { error, .. } => assert!(
            error
                .message
                .contains("edit job refused: repository cannot be fetched"),
            "{error:?}"
        ),
        other => panic!("an unfetchable repo must be refused: {other:?}"),
    }
    assert!(!dir.join("worker/worktrees/example/widgets/job-47").exists());
}

#[test]
fn edit_job_worktree_push_and_removal_use_the_runner_and_bare_repo() {
    let dir = temp_dir("edit-job");
    seed_repo(&dir);
    let (_worker, _listener, mut yardd, _thread) = connected(&dir);
    let worktree = worktree(&mut yardd, 42);
    assert_eq!(
        worktree.path,
        dir.join("worker/worktrees/example/widgets/job-42")
    );
    assert_eq!(worktree.branch, "job/42");
    assert!(!dir.join("worktrees").exists());
    fs::write(worktree.path.join("widget.txt"), "edited\n").unwrap();
    let pushed: JobPush = ok(&mut yardd, 42, push());
    assert_eq!(pushed.branch.as_deref(), Some("job/42"));
    assert!(pushed.head.is_some());
    assert!(on_remote(&dir, "refs/heads/job/42"));
    match call(&mut yardd, 42, push()) {
        Message::Error { error, .. } => {
            assert!(error.message.contains("already has a branch"), "{error:?}")
        }
        other => panic!("second push must refuse: {other:?}"),
    }
    let (): () = ok(&mut yardd, 42, JobGitCall::Remove { repo: REPO.into() });
    let (): () = ok(&mut yardd, 42, JobGitCall::Remove { repo: REPO.into() });
    assert!(!worktree.path.exists());
    assert!(on_remote(&dir, "refs/heads/job/42"));
    match call(
        &mut yardd,
        42,
        JobGitCall::Worktree {
            repo: REPO.into(),
            base: "main".into(),
        },
    ) {
        Message::Error { error, .. } => {
            assert!(error.message.contains("already has a branch"), "{error:?}")
        }
        other => panic!("job branch must not be reused: {other:?}"),
    }
}

#[test]
fn edit_job_bundle_naming_another_ref_is_refused_by_the_workers_bare_repo() {
    use crate::ports::git::live::LiveGit;
    use base64::Engine;
    use base64::engine::general_purpose::STANDARD;

    let dir = temp_dir("edit-other-ref");
    seed_repo(&dir);
    let (worker, _listener, mut yardd, _thread) = connected(&dir);
    let worktree = worktree(&mut yardd, 46);
    fs::write(worktree.path.join("widget.txt"), "edited\n").unwrap();
    let mut runner_git = LiveGit::new(&worker.config.clones, &worker.config.worktrees);
    runner_git.credential_config = LiveGit::credential_config_from_env();
    let (pushed, data) = runner_git
        .bundle_job(REPO, 46, "main", "Edit widgets")
        .unwrap();
    let data = STANDARD.decode(data.unwrap()).unwrap();
    let expected = b"refs/heads/job/46";
    let start = data
        .windows(expected.len())
        .position(|part| part == expected)
        .unwrap();
    let mut wrong = data[..start].to_vec();
    wrong.extend_from_slice(b"refs/heads/main");
    wrong.extend_from_slice(&data[start + expected.len()..]);
    let mut bare = LiveGit::new(worker.config.bare(), worker.config.bare());
    bare.credential_config = LiveGit::credential_config_from_env();
    let error = bare
        .push_bundled_job(REPO, 46, || Ok((pushed, Some(STANDARD.encode(wrong)))))
        .unwrap_err();
    assert!(error.to_string().contains("must hold only"), "{error}");
    assert!(!on_remote(&dir, "refs/heads/job/46"));
    assert!(on_remote(&dir, "refs/heads/main"));
}

#[test]
fn edit_job_without_a_change_pushes_no_branch() {
    let dir = temp_dir("edit-no-change");
    seed_repo(&dir);
    let (_worker, _listener, mut yardd, _thread) = connected(&dir);
    let worktree = worktree(&mut yardd, 43);
    let pushed: JobPush = ok(&mut yardd, 43, push());
    assert_eq!(pushed.head, None);
    assert_eq!(pushed.branch, None);
    assert_eq!(pushed.diff_stat, "no change");
    assert!(!on_remote(&dir, "refs/heads/job/43"));
    let (): () = ok(&mut yardd, 43, JobGitCall::Remove { repo: REPO.into() });
    assert!(!worktree.path.exists());
}

#[test]
fn edit_job_takes_no_token_and_refuses_a_worktree_that_already_exists() {
    let dir = temp_dir("edit-no-credential");
    seed_repo(&dir);
    let (_worker, _listener, mut yardd, _thread) = connected(&dir);
    let _worktree = worktree(&mut yardd, 44);
    match call(
        &mut yardd,
        44,
        JobGitCall::Worktree {
            repo: REPO.into(),
            base: "main".into(),
        },
    ) {
        Message::Error { error, .. } => {
            assert!(error.message.contains("already there"), "{error:?}")
        }
        other => panic!("{other:?}"),
    }
    let reply = yardd.call(
        Message::JobGit {
            id: 2,
            job: 45,
            base_branch: "main".into(),
            call: JobGitCall::Worktree {
                repo: REPO.into(),
                base: "main".into(),
            },
            token: Some("must-not-reach-a-job".into()),
        },
        2,
    );
    assert!(matches!(reply, Message::Error { .. }));
    assert!(!dir.join("worker/worktrees/example/widgets/job-45").exists());
}
