//! A model job other than a build (a question pass, a check, a fix) on a
//! worker host when yardd dies, when the worker dies, and when both die
//! together (t-980, from t-934). Each job waits at a [`Gate`] while the
//! case kills; once the gate opens, the job outlives the restart or ends
//! `lost` and runs again, and the ticket is pushed or parked with a reason.
//!
//! These cases are in-process: a pass needs GitHub, which the real-process
//! restart suite (`tests/restarts/worker_cases.rs`) has none of.

use super::kit::*;
use super::*;

/// The passes `settle` makes over `lane`, on a thread of their own so a
/// hung wait fails the case rather than the run.
fn settled(
    lane: Lane,
    settle: impl FnOnce(&Lane) -> Vec<String> + Send + 'static,
) -> (Lane, Vec<String>) {
    in_thread(move || {
        let passes = settle(&lane);
        (lane, passes)
    })
    .end("the passes after the restart")
}

/// yardd dies while it waits on the held job; a new yardd, which the worker
/// reaches through the relay, passes over the ticket once the job ends.
fn yardd_dies(held: Held, name: &str) {
    let gate = Gate::new(&format!("{name}-go"));
    let lane = held.lane(name, &gate, true);
    pass_dying(&lane, Some(held.kind()), None);
    let key = running(&lane.store, lane.ticket, held.kind()).expect("the held job runs");
    let yardd = Yardd::start(&lane);
    gate.open();
    let (lane, passes) = settled(lane, move |lane| yardd.settle(lane, false));
    assert_outlived_or_reran(&lane, &key);
    assert_settled(&lane, &passes);
}

/// The worker dies while the held job runs and the pass waits on it; a new
/// worker on the same host takes the job up.
fn worker_dies(held: Held, name: &str) {
    let gate = Gate::new(&format!("{name}-go"));
    let lane = held.lane(name, &gate, false);
    let (workers, config) = (lane.shared.workers.clone(), lane.worker.config.clone());
    let store = Store::open(&lane.config.database, Arc::new(SystemClock)).unwrap();
    let (ticket, kind, state) = (lane.ticket, held.kind(), lane.state.clone());
    let passing = in_thread(move || {
        let said = lane_pass(&lane, false);
        (lane, said)
    });
    let mut key = None;
    wait_until("the held job to start", || {
        key = running(&store, ticket, kind);
        key.is_some()
    });
    let key = key.unwrap();
    let connection = workers.get("lane-host").unwrap();
    workers.remove(&connection);
    let restarted = Arc::new(Worker::new(config).unwrap());
    serve_in_thread(restarted.clone());
    // The job runs on under its supervisor, which the new worker watches,
    // or ended with its runner and is collected as it ended.
    wait_until("the restarted worker to take the job up", || {
        runner_for(&restarted.config).lock_watching().contains(&key)
            || state.join(&key).join("exit").exists()
    });
    gate.open();
    let (mut lane, said) = passing.end("the pass over the ticket");
    lane.worker = restarted;
    let (lane, mut passes) = settled(lane, |lane| settle(lane, || lane_pass(lane, false)));
    passes.insert(0, said);
    assert_outlived_or_reran(&lane, &key);
    assert_settled(&lane, &passes);
}

/// yardd and the worker die together while the held job runs: a new yardd
/// on a new address, and a new worker told that address.
fn both_die(held: Held, name: &str) {
    let gate = Gate::new(&format!("{name}-go"));
    let mut lane = held.lane(name, &gate, true);
    pass_dying(&lane, Some(held.kind()), None);
    let key = running(&lane.store, lane.ticket, held.kind()).expect("the held job runs");
    // The old worker never reaches a yardd again: each connection it makes
    // through the relay waits for good.
    lane.relay.as_ref().unwrap().cut(None);
    wait_until("the old yardd to see the worker gone", || {
        lane.shared.workers.get("lane-host").is_none()
    });
    let yardd = Yardd::listen(&lane);
    let mut config = lane.worker.config.clone();
    config.yardd = yardd.addr.clone();
    let mut worker = Worker::new(config).unwrap();
    worker.backoff_min = Duration::from_millis(10);
    worker.backoff_max = Duration::from_millis(200);
    let worker = Arc::new(worker);
    let serving = worker.clone();
    std::thread::spawn(move || drop(serving.run()));
    yardd.registered();
    lane.worker = worker;
    gate.open();
    let (lane, passes) = settled(lane, move |lane| yardd.settle(lane, false));
    assert_outlived_or_reran(&lane, &key);
    assert_settled(&lane, &passes);
}

#[test]
fn a_question_pass_running_when_yardd_dies_outlives_the_restart() {
    yardd_dies(Held::Questions, "questions-yardd");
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
fn a_check_running_when_its_worker_dies_outlives_the_restart_or_reruns() {
    worker_dies(Held::Check, "check-worker");
}

#[test]
fn a_check_running_when_yardd_and_its_worker_die_outlives_them_or_reruns() {
    both_die(Held::Check, "check-both");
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
