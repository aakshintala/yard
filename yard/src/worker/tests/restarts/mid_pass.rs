//! A ticket between two pass steps, and a park being written, when yardd
//! dies (t-980, from t-934). The ticket moves on from where it was once a
//! new yardd is up: no step done twice, no job left running, and a park
//! written once with its reason.
//!
//! These cases are in-process: a pass needs GitHub, which the real-process
//! restart suite (`tests/restarts/worker_cases.rs`) has none of.

use super::kit::*;
use super::*;

/// Its passes on a new yardd, on a thread of their own so a hung wait
/// fails the case rather than the run.
fn after_restart(lane: Lane, asks: bool) -> (Lane, Vec<String>) {
    let yardd = Yardd::start(&lane);
    in_thread(move || {
        let passes = yardd.settle(&lane, asks);
        (lane, passes)
    })
    .end("the passes after the restart")
}

/// The ticket's `parked` events.
fn parks(lane: &Lane) -> Vec<crate::store::EventRow> {
    let events = lane.events().into_iter();
    events.filter(|event| event.name == "parked").collect()
}

/// The number of the ticket's jobs of `kind`.
fn jobs_of(lane: &Lane, kind: JobKind) -> usize {
    let jobs = lane.store.jobs(lane.ticket).unwrap();
    jobs.iter().filter(|job| job.kind == kind).count()
}

#[test]
fn a_ticket_between_pass_steps_when_yardd_dies_moves_on_from_where_it_was() {
    let lane = Lane::open("between-steps", CHECK, FAKE_CLAUDE, true);
    // The build is recorded; yardd dies as it starts the check.
    pass_dying(&lane, None, Some(JobKind::Check));
    assert_eq!(count(&lane, "build.done"), 1, "{:?}", lane.names());
    assert_eq!(count(&lane, "check.done"), 0, "{:?}", lane.names());
    let (lane, passes) = after_restart(lane, false);
    assert_settled(&lane, &passes);
    assert_eq!(count(&lane, "build.done"), 1, "{:?}", lane.names());
    assert_eq!(builds(&lane).len(), 1, "{:?}", builds(&lane));
    // The check after the fix is a second check.done; the first check starts once.
    assert_eq!(count(&lane, "check.started"), 1, "{:?}", lane.names());
}

#[test]
fn a_park_yardd_dies_writing_is_written_once_after_the_restart() {
    let lane = Lane::open("park-killed", CHECK, FAKE_CLAUDE, true);
    // The park is one transaction: a yardd killed while it writes it leaves
    // no row, as this trigger's abort leaves none.
    let db = rusqlite::Connection::open(&lane.config.database).unwrap();
    db.execute_batch(
        "CREATE TRIGGER killed_parking BEFORE INSERT ON events \
         WHEN NEW.name = 'parked' \
         BEGIN SELECT RAISE(ABORT, 'yardd was killed writing the park'); END;",
    )
    .unwrap();
    let said = lane_pass(&lane, true);
    assert!(said.contains("yardd was killed writing the park"), "{said}");
    // The park is written with the question pass's end, so neither is.
    assert!(parks(&lane).is_empty(), "{:?}", lane.names());
    db.execute_batch("DROP TRIGGER killed_parking").unwrap();
    let (lane, passes) = after_restart(lane, true);
    assert_settled(&lane, &passes);
    let parks = parks(&lane);
    assert_eq!(parks.len(), 1, "{:?}", lane.names());
    assert_eq!(parks[0].payload["reason"], "questions", "{:?}", parks[0]);
    assert_eq!(count(&lane, "questions.done"), 1, "{:?}", lane.names());
    // The question pass's end was lost with the park; its job's own record
    // was not, so the pass after the restart reads it, or asks again.
    assert!(
        jobs_of(&lane, JobKind::Questions) <= 2,
        "{:?}",
        lane.names()
    );
}

#[test]
fn a_park_written_just_before_yardd_dies_holds_after_the_restart() {
    let lane = Lane::open("park-written", CHECK, FAKE_CLAUDE, true);
    let said = lane_pass(&lane, true);
    assert_eq!(parks(&lane).len(), 1, "{said}: {:?}", lane.names());
    let jobs = lane.store.jobs(lane.ticket).unwrap().len();
    // The new yardd's worker registers, and its dispatcher stands the parked
    // ticket down: it runs no pass over it until an unpark.
    let _yardd = Yardd::start(&lane);
    assert_eq!(crate::dispatcher::stopped(&lane.events()), Some("parked"));
    assert_settled(&lane, &[]);
    assert_eq!(parks(&lane).len(), 1, "{:?}", lane.names());
    assert_eq!(lane.store.jobs(lane.ticket).unwrap().len(), jobs);
}
