//! A slot guard survives a worker and yardd restart before its command starts.

#[allow(dead_code)]
#[path = "support/freer.rs"]
mod freer_support;
#[allow(dead_code)]
#[path = "restarts/harness.rs"]
mod harness;
#[path = "../src/testing/hermetic.rs"]
mod hermetic;
#[allow(dead_code)]
#[path = "restarts/worker.rs"]
mod worker;

use std::time::Duration;

const START_SPACING: Duration = Duration::from_secs(1);

#[test]
fn a_guard_keeps_its_recorded_hosts_slot_across_both_restarts_before_the_command() {
    use harness::{HOST, Lane, REPO};
    use worker::Rig;
    use yard::ports::job_runner::{JobKind, slots};

    let mut rig = Rig::new("precommand-guard");
    // The bare repository root must not be renameable by other users.
    std::fs::set_permissions(
        &*rig.yard.root,
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .unwrap();
    // The service host is distinct from the worker's execution host. No pass
    // is admitted in the restarted yardd, as after a deploy.
    rig.yard.edit_config(|text| {
        text.replace("host = \"lane-host\"", "host = \"local-host\"")
            .replace(
                "\n[service]\n",
                "\n[hosts.local-host]\nlanes = 1\nbuilds = 1\n\n[service]\n",
            )
    });
    // The runner and the guard must see the same host's worktrees.
    let worker_config = rig.dir().join("worker.toml");
    let text = std::fs::read_to_string(&worker_config).unwrap().replace(
        &format!("worktrees = {:?}", rig.dir().join("worktrees")),
        &format!("worktrees = {:?}", rig.yard.config.worktrees),
    );
    std::fs::write(&worker_config, text).unwrap();
    rig.yard.start();
    rig.start_runner();
    let job = rig.job(JobKind::Build);
    let key = job.dir.file_name().unwrap().to_string_lossy().into_owned();
    let store = rig.yard.store();
    let row = store
        .jobs(job.ticket)
        .unwrap()
        .into_iter()
        .find(|j| j.key == key)
        .unwrap();
    store.set_job_host(row.id, HOST).unwrap();
    let token = "yard_lane_precommand_restart_token";
    store
        .issue_job_token(
            job.ticket,
            &format!("run@{HOST}"),
            &yard::service::actor::hash(token),
            &key,
        )
        .unwrap();
    let worktree = rig
        .yard
        .config
        .worktrees
        .join(REPO)
        .join(job.ticket.to_string());
    std::fs::create_dir_all(&worktree).unwrap();
    assert!(
        hermetic::command(hermetic::git())
            .args(["init", "-q", "-b", "main"])
            .current_dir(&worktree)
            .status()
            .unwrap()
            .success()
    );
    let lane = Lane {
        job: key.clone(),
        token: token.to_string(),
        worktree,
    };
    rig.start_worker();
    rig.wait_registered();
    rig.kill_worker();
    rig.yard.kill();
    rig.mark_unregistered();
    rig.yard.start();
    rig.start_worker();
    rig.wait_registered();

    // Directory preparation blocks only after the first claim, before the
    // command is spawned and its group recorded.
    let cache = rig.yard.config.worktrees.join(".cache").join(REPO);
    let lock = slots::lock_slot(&cache, 1, Duration::ZERO)
        .unwrap()
        .unwrap();
    let mut build = rig.yard.build(&lane);
    assert!(
        rig.yard.wait_for(
            Duration::from_secs(45),
            || {
                rig.yard
                    .holds()
                    .iter()
                    .any(|h| h.key.starts_with(&format!("{key}.slot.")) && h.claim_by_ms.is_none())
            },
            || {}
        ),
        "no claim on the worker host: {}\n{}",
        rig.yard.log(),
        build.stderr()
    );
    assert_eq!(build.guard_pids(&rig.yard).len(), 1);
    assert!(!build.started());
    rig.kill_worker();
    rig.yard.kill();
    rig.mark_unregistered();
    rig.yard.start();
    rig.start_worker();
    rig.wait_registered();
    // Registration is recorded only after the worker's holds are restored.
    assert_eq!(rig.yard.holds().len(), 1);
    assert_eq!(build.guard_pids(&rig.yard).len(), 1);
    drop(lock);
    assert!(
        rig.yard.wait_for(
            Duration::from_secs(30),
            || build.started() && build.recorded(&rig.yard),
            || {}
        ),
        "{}\n{}",
        rig.yard.log(),
        build.stderr()
    );
    build.release();
    assert_eq!(
        build.exit_within(Duration::from_secs(30)),
        Some(0),
        "{}",
        build.stderr()
    );
    assert!(rig.yard.wait_for(
        Duration::from_secs(30),
        || rig.yard.holds().is_empty(),
        || {}
    ));
    let log = rig.yard.log();
    let frees = log
        .lines()
        .filter(|line| line.contains("build slot free") && line.contains(&key))
        .count();
    assert_eq!(frees, 1, "{log}");
}
