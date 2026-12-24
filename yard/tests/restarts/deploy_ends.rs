//! A job that ends while yardd is in a deploy (worker.md section 9a, t-1389),
//! on the kit of `pass.rs` and `deploy.rs`: its worker keeps the result, and
//! it is collected exactly once, when the deploy is kept or by the yardd the
//! store was restored for.
//!
//! Edit it for: a case for a job or activation that runs across a deploy.

use std::fs;
use std::path::{Path, PathBuf};

use yard::ports::job_runner::JobState;
use yard::store::{ActivationState, DeployStep};
use yard::types::TicketId;

use super::deploy::{answered, tick_on, with_role, writes, yard};
use super::pass::{Held, Model, Pass};

/// What a deploy leaves for the case to end it.
struct Deploy {
    /// The file the updater answers in.
    result: PathBuf,
    /// The store's copy from before the new yardd started.
    copy: PathBuf,
    /// The deploy's last request.
    request: String,
    /// What had been written to GitHub when it began.
    written: Vec<String>,
}

/// Stop yardd, copy its store in the middle of a deploy, and start yardd
/// unconfirmed on the store.
fn deploy(pass: &mut Pass) -> Deploy {
    pass.rig.yard.kill();
    let root = pass.rig.yard.root.path().to_path_buf();
    let (result, copy) = (root.join("result.json"), root.join("copy.db"));
    let store = pass.rig.yard.store();
    let deploy = store.begin_deploy("abc123", &[]).unwrap().unwrap();
    store.deploy_step(deploy.id, DeployStep::Workers).unwrap();
    let request = store.deploy_request(deploy.id).unwrap().unwrap();
    drop(store);
    rusqlite::Connection::open(&pass.rig.yard.config.database)
        .unwrap()
        .execute("VACUUM INTO ?1", [copy.to_str().unwrap()])
        .unwrap();
    let deploy = Deploy {
        result,
        copy,
        request,
        written: writes(pass),
    };
    start(pass, &deploy);
    deploy
}

/// Start yardd reading the updater's answer, and wait for the worker.
fn start(pass: &mut Pass, deploy: &Deploy) {
    pass.rig.mark_unregistered();
    pass.rig
        .yard
        .start_with(&[("YARD_TEST_UPDATE_RESULT", &deploy.result)]);
    pass.rig.wait_registered();
}

/// Let the held job with the job dir `dir` end in the deploy, and yardd tick
/// on after it.
fn end_job(pass: &Pass, dir: &Path) {
    pass.open();
    let exit = dir.join("exit");
    pass.wait("the job to end", || exit.exists());
    tick_on(pass);
    assert!(exit.exists(), "the result left the worker\n{}", pass.logs());
}

/// A rig whose ticket's build sent its form and ended while yardd was in a
/// deploy: yardd has the form and has not collected the job.
fn build_ended(name: &str) -> (Pass, TicketId, String, Deploy) {
    let mut pass = Pass::new(name, Held::Build, Model::default());
    pass.start();
    let ticket = pass.ticket();
    let key = pass.held(ticket, Held::Build.kind());
    let deploy = deploy(&mut pass);
    end_job(&pass, &pass.job_dir(&key));
    pass.wait_ended(&key);
    let builds = pass.jobs(ticket, Held::Build.kind());
    assert_eq!(builds.len(), 1, "{}", pass.report(ticket));
    assert_eq!(builds[0].state, None, "{}", pass.report(ticket));
    assert_eq!(pass.count(ticket, "build.done"), 0);
    assert_eq!(writes(&pass), deploy.written);
    (pass, ticket, key, deploy)
}

#[test]
fn a_build_that_ends_in_a_deploy_is_collected_once_when_it_is_kept() {
    let (pass, ticket, key, deploy) = build_ended("deploy-kept");
    fs::write(
        &deploy.result,
        answered(&deploy.request, "keep", "installed"),
    )
    .unwrap();
    assert_eq!(pass.settle(ticket), "merged", "{}", pass.report(ticket));
    let builds = pass.jobs(ticket, Held::Build.kind());
    assert_eq!(builds.len(), 1, "{}", pass.report(ticket));
    assert_eq!(builds[0].key, key);
    assert_eq!(builds[0].state, Some(JobState::Succeeded));
    assert_eq!(pass.count(ticket, "build.done"), 1);
    assert_eq!(pass.count(ticket, "job.retried"), 0);
}

/// D-1389-1: the form went with the store it was sent to, so the restored
/// yardd collects the job with none and starts one more.
#[test]
fn a_build_that_ends_in_a_deploy_is_collected_once_when_the_store_is_restored() {
    let (mut pass, ticket, key, deploy) = build_ended("deploy-restored");
    pass.rig.yard.kill();
    let database = pass.rig.yard.config.database.clone();
    for end in ["-wal", "-shm"] {
        let mut beside = database.clone().into_os_string();
        beside.push(end);
        let _ = fs::remove_file(beside);
    }
    fs::copy(&deploy.copy, &database).unwrap();
    fs::write(
        &deploy.result,
        answered(&deploy.request, "install", "restored"),
    )
    .unwrap();
    start(&mut pass, &deploy);

    assert_eq!(pass.settle(ticket), "merged", "{}", pass.report(ticket));
    let builds = pass.jobs(ticket, Held::Build.kind());
    assert_eq!(builds.len(), 2, "{}", pass.report(ticket));
    assert_eq!(builds[0].key, key);
    assert_eq!(builds[1].state, Some(JobState::Succeeded));
    let mut retried = pass.events(ticket);
    retried.retain(|event| event.name == "job.retried");
    assert_eq!(retried.len(), 1, "{retried:?}");
    assert_eq!(retried[0].payload["rule"], "no_result");
    assert_eq!(retried[0].payload["job"], builds[0].id.0);
    assert_eq!(pass.count(ticket, "build.done"), 1);
}

#[test]
fn an_activation_that_ends_in_a_deploy_is_ended_once_it_is_kept() {
    let mut pass = with_role("deploy-role", Held::Build);
    pass.start();
    let post = [
        "post", "--from", "surveyor", "--ask", "flywheel", "--kind", "post", "--text", "Look.",
    ];
    let sent = yard(&pass, &post);
    assert!(sent.status.success(), "{sent:?}");
    let store = pass.rig.yard.store();
    let first = || store.activations(None, None).unwrap().pop().unwrap();
    pass.wait("the activation to reach its gate", || {
        pass.go.with_extension("pid").exists()
    });
    assert_eq!(first().state, ActivationState::Running);
    let key = first().key.unwrap();

    let deploy = deploy(&mut pass);
    // An activation runs on yardd's own host.
    end_job(&pass, &pass.rig.yard.config.jobs.state.join(&key));
    assert_eq!(first().state, ActivationState::Running, "{}", pass.logs());

    fs::write(
        &deploy.result,
        answered(&deploy.request, "keep", "installed"),
    )
    .unwrap();
    pass.wait("the activation's end", || first().ended_at.is_some());
    assert_eq!(first().key, Some(key));
}
