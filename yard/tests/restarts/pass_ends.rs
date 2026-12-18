//! A build that ends while its worker is down, collected once the worker
//! is back (t-934, state 2 of the restart suite), and one that ends `done`,
//! `stopped` or `lost`, with its files or without, while yardd is down
//! (t-980). Moved here from the in-process suite by t-988: a real yardd,
//! `yard runner` and `yard worker` run the ticket against the fake GitHub
//! server, and each kill is a SIGKILL of a real process. Edit it for: a
//! restart case of how a build ends while a side is down.

use std::fs;

use super::pass::{Held, Model, Pass, ended_lost, exit_marker};
use yard::ports::job_runner::JobState;
use yard::ports::job_runner::supervise::STOPPED;
use yard::store::Job;
use yard::types::TicketId;
use yard::worker::protocol::FILES;

/// A started rig whose ticket's build waits at the gate; the ticket and
/// the build's key.
fn building(name: &str) -> (Pass, TicketId, String) {
    let mut pass = Pass::new(name, Held::Build, Model::default());
    pass.start();
    let ticket = pass.ticket();
    let key = pass.held(ticket, Held::Build.kind());
    (pass, ticket, key)
}

/// The store's record of the ticket's job `key`.
fn job(pass: &Pass, ticket: TicketId, key: &str) -> Job {
    let jobs = pass.rig.jobs_of(ticket).into_iter();
    jobs.into_iter().find(|job| job.key == key).unwrap()
}

/// Remove the job's files, as a job that ended before it wrote any.
fn remove_files(pass: &Pass, key: &str) {
    for name in FILES {
        let _ = fs::remove_file(pass.job_dir(key).join(name));
    }
}

/// A new worker on the same host, in place of the dead one.
fn restart_worker(pass: &mut Pass) {
    pass.rig.mark_unregistered();
    pass.rig.start_worker();
    pass.rig.wait_registered();
}

/// worker.md section 5: a build whose supervisor dies while its worker is
/// down ends `lost` once the worker is back, and the ticket's next pass
/// builds again with a new job: nothing stays `running`.
#[test]
fn a_build_lost_while_its_worker_is_down_ends_lost_and_runs_again() {
    let (mut pass, ticket, key) = building("ends-lost");
    pass.rig.kill_worker();
    pass.kill_job(&key);
    pass.open();
    restart_worker(&mut pass);
    assert_eq!(pass.settle(ticket), "merged", "{}", pass.report(ticket));
    let lost = job(&pass, ticket, &key);
    assert_eq!(lost.state, Some(JobState::Failed), "{lost:?}");
    assert!(ended_lost(&lost), "{lost:?}");
    assert_eq!(
        pass.count(ticket, "build.done"),
        1,
        "{}",
        pass.report(ticket)
    );
    assert_eq!(
        pass.count(ticket, "push.done"),
        1,
        "{}",
        pass.report(ticket)
    );
}

/// t-920 (fixed): a build its worker ended `stopped` before it wrote any
/// job file is collected after the worker restarts, from its `exit`: it
/// ends failed as stopped, and the stop parks the ticket.
#[test]
fn t920_a_build_its_worker_ended_stopped_with_no_files_is_collected() {
    let (mut pass, ticket, key) = building("ends-stopped");
    pass.rig.kill_worker();
    pass.kill_job(&key);
    remove_files(&pass, &key);
    fs::write(pass.job_dir(&key).join("exit"), STOPPED).unwrap();
    pass.open();
    restart_worker(&mut pass);
    assert_eq!(pass.settle(ticket), "parked", "{}", pass.report(ticket));
    let stopped = job(&pass, ticket, &key);
    assert_eq!(stopped.state, Some(JobState::Failed), "{stopped:?}");
    assert_eq!(exit_marker(&stopped).trim(), STOPPED, "{stopped:?}");
    let builds = pass.jobs(ticket, Held::Build.kind());
    assert_eq!(builds.len(), 1, "{}", pass.report(ticket));
}

/// How a build ends while yardd is down.
#[derive(Clone, Copy)]
enum End {
    /// Its harness ends of itself.
    Done,
    /// A stop: its supervisor and harness are gone, its `exit` says so.
    Stopped,
    /// Its supervisor and harness die with no `exit`.
    Lost,
}

/// Whether the pid named first in `lock` lives.
fn alive(lock: &str) -> bool {
    let pid = lock.split_whitespace().next().and_then(|p| p.parse().ok());
    // SAFETY: kill with signal 0 takes plain integers and touches no memory.
    pid.is_some_and(|pid: i32| unsafe { libc::kill(pid, 0) } == 0)
}

/// A build that ends as `end` says while yardd is down, its job files
/// removed unless `files`, and the ticket once a new yardd is up, until it
/// is merged or parked with no job running. The rig, the ticket, the
/// build's record and the marker it ended with.
fn ends_while_yardd_is_down(name: &str, end: End, files: bool) -> (Pass, TicketId, Job, String) {
    let (mut pass, ticket, key) = building(name);
    if let End::Done = end {
        // A job's end goes to yardd, so a build done while yardd is down
        // ended just before: its exit and files come while yardd is down.
        pass.hold_ending();
        pass.open();
        pass.wait_ended(&key);
    }
    pass.rig.yard.kill();
    let dir = pass.job_dir(&key);
    match end {
        End::Done => pass.release_ending(),
        End::Stopped => {
            // The `exit` a stop writes, then no supervisor to write another.
            fs::write(dir.join("exit"), STOPPED).unwrap();
            pass.kill_job(&key);
        }
        End::Lost => pass.kill_job(&key),
    }
    pass.wait("the build to end", || match end {
        End::Lost => !alive(&fs::read_to_string(dir.join("lock")).unwrap_or_default()),
        _ => dir.join("exit").exists(),
    });
    if !files {
        remove_files(&pass, &key);
    }
    pass.open();
    pass.restart_yardd();
    pass.settle(ticket);
    let job = job(&pass, ticket, &key);
    let marker = exit_marker(&job).trim().to_string();
    (pass, ticket, job, marker)
}

#[test]
fn a_build_done_with_its_files_while_yardd_is_down_is_collected_once() {
    let (pass, ticket, job, _) = ends_while_yardd_is_down("down-done", End::Done, true);
    let report = pass.report(ticket);
    assert_eq!(job.state, Some(JobState::Succeeded), "{job:?}");
    assert_eq!(pass.count(ticket, "build.done"), 1, "{report}");
    assert_eq!(pass.jobs(ticket, job.kind).len(), 1, "{report}");
}

#[test]
fn a_build_done_with_no_files_while_yardd_is_down_ends_or_runs_again() {
    let (pass, ticket, job, _) = ends_while_yardd_is_down("down-done-bare", End::Done, false);
    pass.assert_once(ticket, &job.key);
}

/// A stop is someone's: the ticket parks for it rather than build again.
fn assert_stopped_and_parked(pass: &Pass, ticket: TicketId, job: &Job, marker: &str) {
    assert_eq!(job.state, Some(JobState::Failed), "{job:?}");
    assert_eq!(marker, STOPPED, "{job:?}");
    assert_eq!(pass.standing(ticket).as_deref(), Some("parked"));
    assert_eq!(
        pass.jobs(ticket, job.kind).len(),
        1,
        "{}",
        pass.report(ticket)
    );
}

#[test]
fn a_build_stopped_with_its_files_while_yardd_is_down_ends_stopped_and_parks() {
    let (pass, ticket, job, marker) = ends_while_yardd_is_down("down-stopped", End::Stopped, true);
    assert_stopped_and_parked(&pass, ticket, &job, &marker);
}

#[test]
fn a_build_stopped_with_no_files_while_yardd_is_down_ends_stopped_and_parks() {
    let (pass, ticket, job, marker) =
        ends_while_yardd_is_down("down-stopped-bare", End::Stopped, false);
    assert_stopped_and_parked(&pass, ticket, &job, &marker);
}

/// worker.md section 5: lost counts toward no limit; the next pass builds
/// again, once.
fn assert_lost_and_rerun(pass: &Pass, ticket: TicketId, job: &Job) {
    pass.assert_once(ticket, &job.key);
    assert_eq!(job.state, Some(JobState::Failed), "{job:?}");
    assert!(ended_lost(job), "{job:?}");
}

#[test]
fn a_build_lost_with_its_files_while_yardd_is_down_ends_lost_and_runs_again() {
    let (pass, ticket, job, _) = ends_while_yardd_is_down("down-lost", End::Lost, true);
    assert_lost_and_rerun(&pass, ticket, &job);
}

#[test]
fn a_build_lost_with_no_files_while_yardd_is_down_ends_lost_and_runs_again() {
    let (pass, ticket, job, _) = ends_while_yardd_is_down("down-lost-bare", End::Lost, false);
    assert_lost_and_rerun(&pass, ticket, &job);
}
