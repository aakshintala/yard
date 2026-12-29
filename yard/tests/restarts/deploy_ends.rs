//! A job that ends while yardd is in a deploy (worker.md section 9a, t-1389),
//! on the kit of `pass.rs` and `deploy.rs`: its worker keeps the result, and
//! it is collected exactly once, when the deploy is kept or by the yardd the
//! store was restored for. A `yard job end` refused with `deploying` waits
//! and is recorded once, by the yardd that runs after the deploy (t-2411).
//!
//! Edit it for: a case for a job or activation that runs across a deploy.

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread::JoinHandle;

use yard::ports::job_runner::JobState;
use yard::service::server::{Failure, FailureCode, Response};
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
    let deploy = begin(pass);
    start(pass, &deploy);
    deploy
}

/// Stop yardd and copy its store in the middle of a deploy.
fn begin(pass: &mut Pass) -> Deploy {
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
    Deploy {
        result,
        copy,
        request,
        written: writes(pass),
    }
}

/// Put the store's copy back in place of the store, as the helper does when
/// it undoes the deploy, and write its answer. yardd must be down.
fn restore(pass: &Pass, deploy: &Deploy) {
    let database = &pass.rig.yard.config.database;
    for end in ["-wal", "-shm"] {
        let mut beside = database.clone().into_os_string();
        beside.push(end);
        let _ = fs::remove_file(beside);
    }
    fs::copy(&deploy.copy, database).unwrap();
    fs::write(
        &deploy.result,
        answered(&deploy.request, "install", "restored"),
    )
    .unwrap();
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

/// A rig whose ticket's build is waiting to send its form during a deploy:
/// yardd has neither recorded the form nor collected the job.
fn build_ended(name: &str) -> (Pass, TicketId, String, Deploy) {
    let mut pass = Pass::new(name, Held::Build, Model::default());
    pass.start();
    let ticket = pass.ticket();
    let key = pass.held(ticket, Held::Build.kind());
    let deploy = deploy(&mut pass);
    let dir = pass.job_dir(&key);
    pass.open();
    let pending = pass.go.parent().unwrap().join(format!("end.{key}"));
    pass.wait("job end to wait for the deploy", || {
        fs::read_to_string(&pending)
            .unwrap_or_default()
            .contains("waiting for it, asking again in")
    });
    assert!(!dir.join("exit").exists(), "{}", pass.logs());
    let builds = pass.jobs(ticket, Held::Build.kind());
    assert!(
        pass.rig
            .yard
            .store()
            .handoff(builds[0].id)
            .unwrap()
            .is_none()
    );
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

/// The waiting job sends its form to the restored yardd, which records it
/// once and collects the original build without retrying it.
#[test]
fn a_build_that_ends_in_a_deploy_is_collected_once_when_the_store_is_restored() {
    let (mut pass, ticket, key, deploy) = build_ended("deploy-restored");
    pass.rig.yard.kill();
    restore(&pass, &deploy);
    start(&mut pass, &deploy);

    pass.wait_ended(&key);
    assert_eq!(pass.settle(ticket), "merged", "{}", pass.report(ticket));
    let builds = pass.jobs(ticket, Held::Build.kind());
    assert_eq!(builds.len(), 1, "{}", pass.report(ticket));
    assert_eq!(builds[0].key, key);
    assert_eq!(builds[0].state, Some(JobState::Succeeded));
    assert_eq!(pass.count(ticket, "job.retried"), 0);
    assert_eq!(pass.count(ticket, "build.done"), 1);
}

#[test]
fn an_activation_that_ends_in_a_deploy_is_ended_once_it_is_kept() {
    let mut pass = with_role("deploy-role", Held::Build);
    // This test needs the role post to start its activation before the deploy,
    // rather than waiting for the example config's fifteen-minute sweep.
    pass.rig.yard.edit_config(|text| {
        assert!(text.contains("sweep_minutes = 15") || text.contains("sweep_minutes = 0"));
        text.replacen("sweep_minutes = 15", "sweep_minutes = 0", 1)
    });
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

/// A stand-in for a yardd that refuses every command until its deploy is
/// kept: it listens on yardd's address and answers each request `deploying`.
/// The real one does not refuse `yard job end` yet (t-2055).
struct Refusing {
    address: String,
    ends: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    serving: Option<JoinHandle<()>>,
}

impl Refusing {
    fn serve(address: &str) -> Refusing {
        let listener = TcpListener::bind(address).unwrap();
        let ends = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let (seen, stopped) = (ends.clone(), stop.clone());
        let serving = std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                if stopped.load(Ordering::SeqCst) {
                    break;
                }
                if refuse(stream).is_some_and(|body| body.contains("changed")) {
                    seen.fetch_add(1, Ordering::SeqCst);
                }
            }
        });
        Refusing {
            address: address.to_string(),
            ends,
            stop,
            serving: Some(serving),
        }
    }

    /// How many times a job's form was sent and refused.
    fn ends(&self) -> usize {
        self.ends.load(Ordering::SeqCst)
    }
}

impl Drop for Refusing {
    /// Free the address, for the yardd that starts next.
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(&self.address);
        let _ = self.serving.take().unwrap().join();
    }
}

/// Answer one request `deploying`; its body.
fn refuse(stream: TcpStream) -> Option<String> {
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(5)))
        .ok()?;
    let mut reader = BufReader::new(stream);
    let mut length = 0;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).ok()? == 0 {
            return None;
        }
        if line.trim().is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse().ok()?;
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).ok()?;
    let answer = serde_json::to_string(&Response::Error(Failure {
        text: "D-1 is not finished, so nothing was done".into(),
        code: Some(FailureCode::Deploying),
    }))
    .unwrap();
    write!(
        reader.get_mut(),
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n{answer}",
        answer.len()
    )
    .ok()?;
    String::from_utf8(body).ok()
}

/// A build whose `yard job end` is refused twice in a deploy, which `end`
/// then ends with no yardd running; a yardd started after it records the
/// form once, and the ticket merges on that one build.
fn end_waits(name: &str, end: impl FnOnce(&Pass, &Deploy)) {
    let mut pass = Pass::new(name, Held::Build, Model::default());
    pass.start();
    let ticket = pass.ticket();
    let key = pass.held(ticket, Held::Build.kind());
    let deploy = begin(&mut pass);
    let refusing = Refusing::serve(pass.rig.yard.listen());
    pass.open();
    pass.wait("the end to be refused twice", || refusing.ends() >= 2);
    let job = pass.jobs(ticket, Held::Build.kind()).remove(0).id;
    assert!(pass.rig.yard.store().handoff(job).unwrap().is_none());
    drop(refusing);
    end(&pass, &deploy);
    start(&mut pass, &deploy);

    pass.wait_ended(&key);
    assert_eq!(pass.settle(ticket), "merged", "{}", pass.report(ticket));
    let builds = pass.jobs(ticket, Held::Build.kind());
    assert_eq!(builds.len(), 1, "{}", pass.report(ticket));
    assert_eq!(builds[0].state, Some(JobState::Succeeded));
    let handoff = pass.rig.yard.store().handoff(job).unwrap().unwrap();
    assert_eq!(handoff.outcome, "done");
    assert_eq!(pass.count(ticket, "build.done"), 1);
    assert_eq!(pass.count(ticket, "job.retried"), 0);
    let logs = pass.logs();
    assert!(logs.contains("waiting for it, asking again in"), "{logs}");
}

#[test]
fn a_job_end_refused_in_a_deploy_is_recorded_once_when_it_is_kept() {
    end_waits("deploy-end-kept", |_, deploy| {
        fs::write(
            &deploy.result,
            answered(&deploy.request, "keep", "installed"),
        )
        .unwrap();
    });
}

#[test]
fn a_job_end_refused_in_a_deploy_is_recorded_once_when_it_is_undone() {
    end_waits("deploy-end-undone", restore);
}
