//! `yard job log`: who reads a check's log, from `yardd`'s host and from a
//! worker host, and each refusal.

use crate::StoreConfig;
use std::io::{BufRead, BufReader};
use std::net::TcpStream;

use base64::Engine as _;

use super::*;
use crate::ports::job_runner::{JobKind, JobState};
use crate::types::JobId;
use crate::worker::protocol::Message;

const LOG: &str = "running 2 tests\ntest ui::draws ... FAILED\ntest ui::ok ... ok\nlast line\n";

struct World {
    server: Server,
    store: Store,
    peers: Vec<TcpStream>,
    _dir: crate::testing::TempDir,
}

fn world(name: &str) -> World {
    let dir = crate::testing::TempDir::new("job-log", name);
    let mut config = slot_host_tests::config(&dir, &["box"], 2);
    // The chief is a role that does not own the repo.
    let roles = config.roles.as_mut().unwrap();
    roles.get_mut("switchyard").unwrap().chief = true;
    let repo = config.repos.keys().next().unwrap().clone();
    let (server, peers) = slot_host_tests::server(config, &[("box", &[&repo], false)]);
    let store = Store::open_configured(&server.config.get(), server.clock.clone()).unwrap();
    World {
        server,
        store,
        peers,
        _dir: dir,
    }
}

impl World {
    /// A job of `kind` run on `host`: its id and its job dir.
    fn job(&self, kind: JobKind, host: &str) -> (JobId, std::path::PathBuf) {
        let ticket = crate::store::testing::ticket(&self.store, host, &[]).id;
        let run = self.store.start_run(ticket, host).unwrap();
        let job = self.store.new_job(run, ticket, kind).unwrap();
        let dir = self.server.config.get().jobs.state.join(&job.key);
        std::fs::create_dir_all(&dir).unwrap();
        (job.id, dir)
    }

    fn failed(&self, job: JobId, log: &std::path::Path) {
        self.store
            .finish_job(job, JobState::Failed, &log.to_string_lossy(), None)
            .unwrap();
    }

    fn ask(&self, role: &str, args: &[&str]) -> Result<crate::cli::Output, String> {
        let command = crate::cli::Cli::try_parse_from([&["yard", "job", "log"], args].concat())
            .unwrap()
            .command;
        self.run(actor::Actor::Identity(format!("role:{role}")), command)
    }

    fn run(&self, actor: actor::Actor, command: Command) -> Result<crate::cli::Output, String> {
        let caller = Caller {
            actor,
            token: Presented::None,
        };
        let request = Request {
            command,
            stdin: String::new(),
            token: None,
        };
        self.server
            .execute(&request, &caller, None, &mut || false)
            .map_err(|error| error.to_string())
    }

    fn owning(&self) -> String {
        let config = self.server.config.get();
        let repo = config.repos.keys().next().unwrap();
        config.repo_role(repo).unwrap().to_string()
    }

    /// Answer the worker `box`'s fetches from its job files, by name.
    fn serve(&self, files: Vec<(&'static str, String)>) {
        let peer = self.peers[0].try_clone().unwrap();
        let connection = self.server.shared.workers.get("box").unwrap();
        std::thread::spawn(move || {
            for line in BufReader::new(peer).lines() {
                let Ok(Message::Fetch {
                    id,
                    file,
                    offset,
                    max,
                    ..
                }) = serde_json::from_str(&line.unwrap())
                else {
                    continue;
                };
                let log = files
                    .iter()
                    .find(|(name, _)| file.as_deref() == Some(*name))
                    .map_or(&[][..], |(_, log)| log.as_bytes());
                let from = usize::try_from(offset).unwrap().min(log.len());
                let to = log.len().min(from + usize::try_from(max).unwrap());
                let data = base64::engine::general_purpose::STANDARD.encode(&log[from..to]);
                connection.receive(Message::Reply {
                    id,
                    ok: serde_json::json!({"data": data, "eof": to == log.len()}),
                });
            }
        });
    }
}

#[test]
fn the_owning_role_reads_a_failed_checks_log_from_yardds_host_and_a_workers() {
    let world = world("read");
    let role = world.owning();
    world.serve(vec![
        ("rerun/stdout", LOG.to_string()),
        ("stdout", "half way\n".to_string()),
    ]);
    for host in ["test-host", "box"] {
        let (job, dir) = world.job(JobKind::Check, host);
        // The worker's check failed in its rerun, and yardd holds no copy.
        let log = match host {
            "box" => dir.join("rerun/stdout"),
            _ => {
                std::fs::write(dir.join("stdout"), LOG).unwrap();
                dir.join("stdout")
            }
        };
        world.failed(job, &log);
        let out = world.ask(&role, &[&job.0.to_string()]).unwrap();
        assert_eq!(out.value["failed_tests"], serde_json::json!(["ui::draws"]));
        assert!(out.text.ends_with("last line\n"), "{}", out.text);
        assert_eq!(out.value["running"], false);
    }
    // A check still running on the worker is fetched from it.
    let (job, _) = world.job(JobKind::Check, "box");
    let out = world.ask(&role, &[&job.0.to_string()]).unwrap();
    assert!(out.text.contains("still running"), "{}", out.text);
    assert!(out.text.ends_with("half way\n"), "{}", out.text);
    // An ended local job can record a status rather than a path.
    let (job, dir) = world.job(JobKind::Build, "test-host");
    std::fs::write(dir.join("stdout"), LOG).unwrap();
    world
        .store
        .finish_job(job, JobState::Failed, "lost: stopped", None)
        .unwrap();
    assert!(
        world
            .ask(&role, &[&job.0.to_string()])
            .unwrap()
            .text
            .ends_with("last line\n")
    );
}

#[test]
fn a_long_log_prints_every_failed_test_and_out_writes_all_of_it() {
    let world = world("long");
    let role = world.owning();
    // One failed test early, one across the first MiB's end, then the tail.
    let mut log = "test early::breaks ... FAILED\n".to_string();
    while log.len() < (1 << 20) - 100 {
        log.push_str("filler\n");
    }
    log.push_str(&"x".repeat((1 << 20) - 11 - log.len()));
    log.push_str("\ntest edge::spans ... FAILED\n");
    log.push_str(&"filler\n".repeat(2_000));
    log.push_str("last line\n");
    world.serve(vec![("stdout", log.clone())]);
    for host in ["test-host", "box"] {
        let (job, dir) = world.job(JobKind::Check, host);
        if host != "box" {
            std::fs::write(dir.join("stdout"), &log).unwrap();
        }
        world.failed(job, &dir.join("stdout"));

        let out = world.ask(&role, &[&job.0.to_string()]).unwrap();
        assert_eq!(
            out.value["failed_tests"],
            serde_json::json!(["early::breaks", "edge::spans"])
        );
        assert!(
            out.text.contains("early::breaks\nedge::spans\n"),
            "{}",
            out.text
        );
        assert!(out.text.ends_with("last line\n"), "{}", out.text);
        assert!(out.text.len() <= 4_000, "{}", out.text.len());

        let file = dir.join("whole.log");
        crate::cli::job_log::write_out(job.0, &file, &mut |command, _| {
            let actor = actor::Actor::Identity(format!("role:{role}"));
            Ok(world.run(actor, command).unwrap())
        })
        .unwrap();
        assert!(std::fs::read_to_string(file).unwrap() == log, "{host}");
    }
}

#[test]
fn the_chief_the_owner_and_admin_read_a_log_of_a_repo_they_do_not_own() {
    let world = world("readers");
    assert_eq!(world.owning(), "flywheel");
    let (job, dir) = world.job(JobKind::Check, "test-host");
    std::fs::write(dir.join("stdout"), LOG).unwrap();
    world.failed(job, &dir.join("stdout"));
    let job = job.0.to_string();
    for actor in [
        actor::Actor::Identity("role:switchyard".to_string()),
        actor::Actor::Owner,
        actor::Actor::Identity("owner".to_string()),
        actor::Actor::Admin,
    ] {
        let command = crate::cli::Cli::try_parse_from(["yard", "job", "log", &job])
            .unwrap()
            .command;
        let out = world
            .run(actor.clone(), command)
            .unwrap_or_else(|error| panic!("{}: {error}", actor.name()));
        assert!(out.text.ends_with("last line\n"), "{}", out.text);
    }
}

#[test]
fn a_worker_fetch_failure_still_prints_the_retained_tail() {
    use std::io::{Seek, SeekFrom, Write};
    let world = world("cut-worker-missing");
    let role = world.owning();
    let (job, dir) = world.job(JobKind::Build, "box");
    let path = dir.join("stdout");
    let mut copy = std::fs::File::create(&path).unwrap();
    copy.seek(SeekFrom::Start(crate::ports::job_runner::remote::KEEP))
        .unwrap();
    copy.write_all(b"retained tail\n").unwrap();
    world.failed(job, &path);
    let peer = world.peers[0].try_clone().unwrap();
    let connection = world.server.shared.workers.get("box").unwrap();
    std::thread::spawn(move || {
        for line in BufReader::new(peer).lines() {
            if let Ok(Message::Fetch { id, .. }) = serde_json::from_str(&line.unwrap()) {
                connection.receive(Message::Error {
                    id,
                    error: crate::worker::protocol::CallError {
                        kind: "failed".into(),
                        message: "cleaned up".into(),
                        wait_secs: None,
                    },
                });
            }
        }
    });
    let out = world.ask(&role, &[&job.0.to_string()]).unwrap();
    assert!(out.text.contains("only the end"), "{}", out.text);
    assert!(out.text.ends_with("retained tail\n"), "{}", out.text);
    let file = dir.join("whole.log");
    let result = crate::cli::job_log::write_out(job.0, &file, &mut |command, _| {
        let actor = actor::Actor::Identity(format!("role:{role}"));
        world
            .run(actor, command)
            .map_err(crate::cli::CliError::Service)
    });
    assert!(result.is_err());
    assert!(!file.exists());
}

#[test]
fn a_log_is_refused_to_another_role_and_each_other_way_says_why() {
    let world = world("refuse");
    let role = world.owning();
    let (check, dir) = world.job(JobKind::Check, "test-host");
    std::fs::write(dir.join("stdout"), LOG).unwrap();
    world.failed(check, &dir.join("stdout"));
    let check = check.0.to_string();
    let error = world.ask("stranger", &[&check]).unwrap_err();
    assert!(error.contains(&format!("owned by role {role}")), "{error}");

    let (review, _) = world.job(JobKind::Review, "test-host");
    for job in [review.0.to_string(), "999".to_string()] {
        let error = world.ask(&role, &[&job]).unwrap_err();
        assert!(error.contains("yard session show"), "{error}");
        assert!(error.contains("yard job output"), "{error}");
    }

    std::fs::remove_file(dir.join("stdout")).unwrap();
    let error = world.ask(&role, &[&check]).unwrap_err();
    assert!(error.contains("cleaned up"), "{error}");

    let (running, _) = world.job(JobKind::Build, "box");
    let (ended, dir) = world.job(JobKind::Check, "box");
    world.failed(ended, &dir.join("stdout"));
    let worker = world.server.shared.workers.get("box").unwrap();
    world.server.shared.workers.remove(&worker);
    let error = world.ask(&role, &[&running.0.to_string()]).unwrap_err();
    assert!(
        error.contains("still running and host box is not connected"),
        "{error}"
    );
    let error = world.ask(&role, &[&ended.0.to_string()]).unwrap_err();
    assert!(error.contains("host box is not connected"), "{error}");
}
