//! The restart cases that need a pass (t-988, moved from the in-process
//! suite where t-980 left them): a real `yardd`, `yard runner` and
//! `yard worker` run each ticket's jobs under real `yard supervise`
//! processes, against the fake GitHub server and the stand-in model of
//! `pass.rs`. One ticket runs from pick to merge; then a question pass, a
//! check or a fix held at its gate while yardd, the worker or both are
//! killed with SIGKILL, a ticket between two steps, and a park being
//! written when yardd dies. Each ticket then merges or parks with its
//! reason, with no job left running, lost without a rerun, or run twice.
//! Builds that end while a side is down are in `pass_ends.rs`. Edit it for:
//! a restart case of a pass's steps.

use std::time::Duration;

use super::pass::{Held, Model, Pass};
use yard::ports::job_runner::JobState;
use yard::types::TicketId;

/// worker.md: one ticket goes from pick to merge on a real yardd and worker
/// against the fake server, and main on the remote holds its widget.
#[test]
fn a_ticket_runs_from_pick_to_merge_against_the_fake_github() {
    let mut pass = Pass::new("pick-merge", Held::Nothing, Model::default());
    pass.open();
    pass.start();
    let ticket = pass.ticket();
    assert_eq!(pass.settle(ticket), "merged", "{}", pass.report(ticket));
    let pulls = pass.code_host.pulls();
    assert_eq!(pulls.len(), 1, "{pulls:?}");
    assert!(pulls[0].merged.is_some(), "{pulls:?}");
    let remote = pass.code_host.state().remote().to_path_buf();
    let widget = super::github::git(&remote, &["show", "main:widget.txt"]);
    assert_eq!(
        widget.as_deref(),
        Some("built\n"),
        "{}",
        pass.report(ticket)
    );
}

/// A started rig whose ticket's `held` job waits at the gate, with the
/// model giving a finding when the fix is held; the ticket and the key.
fn holding(name: &str, held: Held) -> (Pass, TicketId, String) {
    let model = Model {
        finds: held == Held::Fix,
        ..Model::default()
    };
    let mut pass = Pass::new(name, held, model);
    pass.start();
    let ticket = pass.ticket();
    let key = pass.held(ticket, held.kind());
    (pass, ticket, key)
}

/// Open the gate and wait for the ticket to settle: the held job outlived
/// the restart, a check too (t-2330), and none ran twice.
fn settles(pass: &Pass, ticket: TicketId, key: &str) {
    pass.open();
    pass.settle(ticket);
    pass.assert_once(ticket, key);
    let held = pass.rig.jobs_of(ticket);
    let held = held.iter().find(|job| job.key == key).unwrap();
    assert_eq!(
        held.state,
        Some(JobState::Succeeded),
        "{}",
        pass.report(ticket)
    );
}

/// The worker and its runner die together, as in a deploy of yard, while the
/// held job runs under its supervisor.
fn worker_and_runner_die(held: Held, name: &str) {
    let (mut pass, ticket, key) = holding(name, held);
    pass.rig.kill_worker();
    pass.rig.kill_runner();
    pass.rig.mark_unregistered();
    pass.rig.start_runner();
    pass.rig.start_worker();
    pass.rig.wait_registered();
    settles(&pass, ticket, &key);
}

/// yardd dies while the held job runs; a new yardd on the same root takes
/// the worker's register and passes over the ticket once the job ends.
fn yardd_dies(held: Held, name: &str) {
    let (mut pass, ticket, key) = holding(name, held);
    pass.rig.yard.kill();
    pass.restart_yardd();
    settles(&pass, ticket, &key);
}

/// The worker dies while the held job runs under its supervisor; a new
/// worker on the same host takes the job up.
fn worker_dies(held: Held, name: &str) {
    let (mut pass, ticket, key) = holding(name, held);
    pass.rig.kill_worker();
    pass.rig.mark_unregistered();
    pass.rig.start_worker();
    pass.rig.wait_registered();
    settles(&pass, ticket, &key);
}

/// yardd and the worker die together while the held job runs.
fn both_die(held: Held, name: &str) {
    let (mut pass, ticket, key) = holding(name, held);
    pass.rig.yard.kill();
    pass.rig.kill_worker();
    pass.restart_yardd();
    settles(&pass, ticket, &key);
}

#[test]
fn a_question_pass_running_when_yardd_dies_outlives_the_restart() {
    yardd_dies(Held::Questions, "questions-yardd");
}

#[test]
fn an_edit_during_questions_survives_a_yardd_restart() {
    use yard::ports::job_runner::JobKind;
    use yard::store::TicketEdit;

    let (mut pass, ticket, _) = holding("questions-edited-restart", Held::Questions);
    let store = pass.rig.yard.store();
    let revision = store.ticket(ticket).unwrap().revision;
    store
        .edit_ticket(
            ticket,
            &TicketEdit {
                at: Some(revision),
                title: Some("Build the revised widget"),
                body: None,
                by: "owner",
                running: false,
            },
        )
        .unwrap();
    drop(store);
    pass.rig.yard.kill();
    pass.restart_yardd();
    pass.open();
    assert_eq!(pass.settle(ticket), "merged", "{}", pass.report(ticket));
    assert_eq!(
        pass.jobs(ticket, JobKind::Questions).len(),
        2,
        "{}",
        pass.report(ticket)
    );
    let events = pass.names(ticket);
    let questions = events
        .iter()
        .position(|name| name == "questions.done")
        .unwrap();
    let build = events.iter().position(|name| name == "build.done").unwrap();
    assert!(questions < build, "{events:?}");
    assert_eq!(pass.count(ticket, "questions.done"), 1);
}

#[test]
fn a_question_pass_running_when_its_worker_dies_outlives_the_restart() {
    worker_dies(Held::Questions, "questions-worker");
}

#[test]
fn a_question_pass_running_when_yardd_and_its_worker_die_outlives_them() {
    both_die(Held::Questions, "questions-both");
}

#[test]
fn a_check_running_when_yardd_dies_outlives_the_restart() {
    yardd_dies(Held::Check, "check-yardd");
}

#[test]
fn a_check_running_when_its_worker_dies_outlives_the_restart() {
    worker_dies(Held::Check, "check-worker");
}

#[test]
fn a_check_running_when_yardd_and_its_worker_die_outlives_them() {
    both_die(Held::Check, "check-both");
}

#[test]
fn a_check_running_when_its_worker_and_runner_die_outlives_the_restart() {
    worker_and_runner_die(Held::Check, "check-runner");
}

#[test]
fn a_fix_running_when_yardd_dies_outlives_the_restart() {
    yardd_dies(Held::Fix, "fix-yardd");
}

#[test]
fn a_fix_running_when_its_worker_dies_outlives_the_restart() {
    worker_dies(Held::Fix, "fix-worker");
}

#[test]
fn a_fix_running_when_yardd_and_its_worker_die_outlives_them() {
    both_die(Held::Fix, "fix-both");
}

/// yardd is killed once the build is recorded and the check is held at its
/// gate, so the check has not finished: the new yardd goes on from the
/// check, building nothing again and running the check once.
#[test]
fn a_ticket_between_pass_steps_when_yardd_dies_moves_on_from_where_it_was() {
    let mut pass = Pass::new("between-steps", Held::Check, Model::default());
    pass.start();
    let ticket = pass.ticket();
    pass.held(ticket, Held::Check.kind());
    let before = pass.report(ticket);
    assert_eq!(pass.count(ticket, "build.done"), 1, "{before}");
    assert_eq!(pass.count(ticket, "check.done"), 0, "{before}");
    assert_eq!(pass.standing(ticket), None, "{before}");
    pass.rig.yard.kill();
    pass.restart_yardd();
    pass.open();
    assert_eq!(pass.settle(ticket), "merged", "{}", pass.report(ticket));
    let report = pass.report(ticket);
    assert_eq!(pass.count(ticket, "build.done"), 1, "{report}");
    assert_eq!(pass.jobs(ticket, Held::Build.kind()).len(), 1, "{report}");
    // One check ran. A check row the killed yardd made but never launched
    // ends `not started` and another takes its place; one it launched and
    // had not yet marked `check.started` is found running and taken over
    // by the new yardd, which writes no `check.started` for it.
    let checks = pass.jobs(ticket, Held::Check.kind());
    let ran = checks.iter().filter(|check| {
        check
            .log
            .as_deref()
            .is_none_or(|log| !log.starts_with("not started"))
    });
    assert_eq!(ran.count(), 1, "{report}");
    assert_eq!(pass.count(ticket, "check.done"), 1, "{report}");
    assert!(pass.count(ticket, "check.started") <= 1, "{report}");
}

/// A table only the trigger below writes.
const SCRATCH: &str = "CREATE TABLE scratch (blob BLOB);";

/// A trigger that, inside the transaction that writes a park, writes far
/// more than SQLite's page cache holds, so the pages spill to the database's
/// files before any commit, and then stalls for seconds, so yardd is killed
/// with the transaction open. Nothing else yardd writes is this large.
const STALLED_PARKING: &str = "CREATE TRIGGER stalled_parking BEFORE INSERT ON events \
     WHEN NEW.name = 'parked' \
     BEGIN \
     INSERT INTO scratch SELECT randomblob(1000) FROM (WITH RECURSIVE c(x) AS \
     (SELECT 1 UNION ALL SELECT x + 1 FROM c WHERE x < 60000) SELECT x FROM c); \
     SELECT count(*) FROM (WITH RECURSIVE c(x) AS \
     (SELECT 1 UNION ALL SELECT x + 1 FROM c WHERE x < 4000000000) SELECT x FROM c); \
     END;";

/// The bytes of the database's own files: the database, its log, its journal.
fn database_bytes(database: &std::path::Path) -> u64 {
    let name = database.file_name().unwrap().to_string_lossy().into_owned();
    std::fs::read_dir(database.parent().unwrap())
        .unwrap()
        .flatten()
        .filter(|file| file.file_name().to_string_lossy().starts_with(&name))
        .map(|file| file.metadata().map_or(0, |meta| meta.len()))
        .sum()
}

/// yardd dies inside the transaction that writes the question pass's park:
/// the park is written once, with its reason, after the restart.
#[test]
fn a_park_yardd_dies_writing_is_written_once_after_the_restart() {
    let model = Model {
        asks: true,
        ..Model::default()
    };
    let mut pass = Pass::new("park-killed", Held::Questions, model);
    pass.start();
    let ticket = pass.ticket();
    pass.held(ticket, Held::Questions.kind());
    let db = rusqlite::Connection::open(&pass.rig.yard.config.database).unwrap();
    db.busy_timeout(Duration::from_secs(30)).unwrap();
    db.execute_batch(SCRATCH).unwrap();
    db.execute_batch(STALLED_PARKING).unwrap();
    let database = pass.rig.yard.config.database.clone();
    let before = database_bytes(&database);
    pass.open();
    // The trigger's 60 MB of rows overflow the page cache, so the database's
    // files grow by megabytes before the transaction commits: only a yardd
    // inside the park's trigger does that, and it stays there, stalled.
    pass.wait("yardd to spill the park transaction's pages", || {
        database_bytes(&database) > before + 8_000_000
    });
    pass.rig.yard.kill();
    assert!(pass.parks(ticket).is_empty(), "{}", pass.report(ticket));
    db.execute_batch("DROP TRIGGER stalled_parking").unwrap();
    drop(db);
    pass.restart_yardd();
    assert_eq!(pass.settle(ticket), "parked", "{}", pass.report(ticket));
    let (parks, report) = (pass.parks(ticket), pass.report(ticket));
    assert_eq!(parks.len(), 1, "{report}");
    assert_eq!(parks[0].payload["reason"], "questions", "{:?}", parks[0]);
    assert_eq!(pass.count(ticket, "questions.done"), 1, "{report}");
    // The question pass's end was lost with the park; its job's own record
    // was not, so the pass after the restart reads it, or asks again.
    assert!(
        pass.jobs(ticket, Held::Questions.kind()).len() <= 2,
        "{report}"
    );
}

/// A park written just before yardd dies holds: the new yardd's dispatcher
/// stands the ticket down and runs no job for it.
#[test]
fn a_park_written_just_before_yardd_dies_holds_after_the_restart() {
    let model = Model {
        asks: true,
        ..Model::default()
    };
    let mut pass = Pass::new("park-written", Held::Nothing, model);
    pass.open();
    pass.start();
    let ticket = pass.ticket();
    assert_eq!(pass.settle(ticket), "parked", "{}", pass.report(ticket));
    let jobs = pass.rig.jobs_of(ticket).len();
    pass.rig.yard.kill();
    pass.restart_yardd();
    // A second ticket is the barrier: the dispatcher takes tickets in id
    // order, so once it has launched a job for the newer one it has already
    // passed over the parked one in that tick.
    let newer = pass.ticket();
    pass.wait(
        "the new yardd's dispatcher to start the newer ticket",
        || !pass.rig.jobs_of(newer).is_empty(),
    );
    assert_eq!(pass.settle(ticket), "parked", "{}", pass.report(ticket));
    assert_eq!(pass.parks(ticket).len(), 1, "{}", pass.report(ticket));
    assert_eq!(
        pass.rig.jobs_of(ticket).len(),
        jobs,
        "{}",
        pass.report(ticket)
    );
}
