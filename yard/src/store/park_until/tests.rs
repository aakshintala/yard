//! A held and a pending `--until`: what fires it while the stop runs, its
//! write with the stop's, and the two clocks of a park (parks.md section 4).

use std::time::Duration;

use crate::cli::{JobStop, UntilArg, stop_jobs};
use crate::conductor::ParkReason;
use crate::dispatcher::park_here;
use crate::ports::job_runner::{JobKind, JobState};
use crate::store::Store;
use crate::store::testing::{store, ticket};
use crate::types::{JobId, TicketId};

const HOUR: Duration = Duration::from_secs(3_600);
const MINUTE: Duration = Duration::from_secs(60);

fn alerts(store: &Store) -> Vec<String> {
    store
        .alert_stale_parks(4, 30)
        .unwrap()
        .into_iter()
        .map(|post| post.body)
        .collect()
}

/// A stop of a new ticket that waits for the host `a`, parked.
fn waiting(store: &Store) -> TicketId {
    let id = ticket(store, "one", &[]).id;
    let until = store
        .check_until(id, "flywheel", "host:a:free", &["a".to_string()])
        .unwrap();
    store.set_until(id, "flywheel", &until).unwrap();
    park_here(store, id, ParkReason::Stopped, "stopped".to_string()).unwrap();
    id
}

#[test]
fn a_replaced_trigger_is_not_settled_from_a_stale_snapshot() {
    use super::Pending;
    use std::collections::BTreeSet;
    let (store, _) = store();
    let id = ticket(&store, "one", &[]).id;
    let hosts = ["a".to_string()];
    let until = store
        .check_until(id, "flywheel", "host:a:free", &hosts)
        .unwrap();
    store.set_until(id, "flywheel", &until).unwrap();
    parked(&store, id);
    store.fire_host_free("a").unwrap();
    let copied = Pending {
        ticket: id,
        by: "flywheel".to_string(),
        until,
        met: true,
        skip_parks: Some(id),
    };
    let replacement = store
        .check_until(id, "flywheel", "deploy:done", &hosts)
        .unwrap();
    store.set_until(id, "flywheel", &replacement).unwrap();
    store
        .joined(|| store.settle_until(&copied, &BTreeSet::from(["a"])))
        .unwrap();
    assert_eq!(
        store.pending_until(id).unwrap().as_deref(),
        Some("deploy:done")
    );
    assert!(
        !store
            .events(id)
            .unwrap()
            .iter()
            .any(|event| event.name == "unparked")
    );
}

#[test]
fn the_stale_clock_starts_when_the_until_ends() {
    let (store, clock) = store();
    // A taker that is there: its limit is the stale hours.
    store.waiter_opened("flywheel", None).unwrap();
    waiting(&store);
    clock.advance(HOUR * 5);
    store.settle_untils(&["a".to_string()]).unwrap();
    assert!(alerts(&store).is_empty(), "no stale alert while it waits");
    // The host leaves the config: it can no longer fire.
    store.settle_untils(&[]).unwrap();
    assert!(alerts(&store).is_empty());
    clock.advance(HOUR * 3 + MINUTE * 59);
    assert!(alerts(&store).is_empty());
    clock.advance(MINUTE);
    assert_eq!(alerts(&store).len(), 1);
}

#[test]
fn the_day_alert_counts_from_the_park_while_the_until_is_pending() {
    let (store, clock) = store();
    let id = waiting(&store);
    clock.advance(HOUR * 23 + MINUTE * 59);
    assert!(alerts(&store).is_empty());
    clock.advance(MINUTE);
    assert_eq!(alerts(&store).len(), 1);
    assert!(store.pending_until(id).unwrap().is_some());
}

/// A new ticket with one build running.
fn building(store: &Store, title: &str) -> (TicketId, JobId) {
    let id = ticket(store, title, &[]).id;
    let run = store.start_run(id, "test-host").unwrap();
    let job = store.new_job(run, id, JobKind::Build).unwrap().id;
    (id, job)
}

/// `flywheel` stops `id` until `until`; `stop` runs in place of the host's.
fn stop(
    store: &Store,
    id: TicketId,
    until: &str,
    stop: &dyn Fn(),
) -> Result<String, crate::cli::CliError> {
    let hosts = ["a".to_string()];
    let until = UntilArg {
        trigger: Some(until),
        hosts: &hosts,
    };
    let by = Some("flywheel".to_string());
    stop_jobs(store, id, &by, "drain", until, None, &|_| {
        stop();
        Ok(JobStop::Stopped)
    })
    .map(|output| output.text)
}

fn unparked(store: &Store, id: TicketId) -> bool {
    store.settle_untils(&["a".to_string()]).unwrap();
    store.events(id).unwrap().pop().unwrap().name == "unparked"
}

fn parked(store: &Store, id: TicketId) {
    park_here(store, id, ParkReason::Stopped, "stopped".to_string()).unwrap();
}

fn held(store: &Store) -> i64 {
    let count = "SELECT COUNT(*) FROM park_untils_held";
    store.conn.query_row(count, [], |row| row.get(0)).unwrap()
}

/// The clock never advances: every time here is the same millisecond.
#[test]
fn a_job_end_counts_by_its_order_and_not_its_time() {
    let (store, _clock) = store();
    let (id, _) = building(&store, "one");
    let (other, first) = building(&store, "two");
    let run = store.start_run(other, "test-host").unwrap();
    let second = store.new_job(run, other, JobKind::Check).unwrap().id;
    let end = |job| {
        store
            .finish_job(job, JobState::Succeeded, "", None)
            .unwrap()
    };
    end(first);
    // The ticket as a role may write it, with no `t-`.
    stop(&store, id, &format!("ticket:{}:job_ended", other.0), &|| {}).unwrap();
    parked(&store, id);
    assert!(!unparked(&store, id), "the job had ended before the stop");
    end(second);
    assert!(unparked(&store, id));
}

#[test]
fn what_happens_while_the_stop_runs_fires_the_until() {
    let (store, _clock) = store();
    store.start_yardd_run_of("0.1.0+aaa").unwrap();
    let (free, _) = building(&store, "one");
    stop(&store, free, "host:a:free", &|| {
        store.fire_host_free("a").unwrap();
    })
    .unwrap();
    let (deploy, _) = building(&store, "two");
    stop(&store, deploy, "deploy:done", &|| {
        store.start_yardd_run_of("0.1.0+bbb").unwrap();
    })
    .unwrap();
    for id in [free, deploy] {
        parked(&store, id);
        assert!(unparked(&store, id), "{id}");
    }
    assert_eq!(held(&store), 0);
}

#[test]
fn the_until_is_written_with_the_first_recorded_stop() {
    let (store, _clock) = store();
    let (id, _) = building(&store, "one");
    let run = store.start_run(id, "test-host").unwrap();
    store.new_job(run, id, JobKind::Check).unwrap();
    // What the record holds as each job's stop begins: a process that dies
    // there leaves this.
    let seen = std::cell::RefCell::new(Vec::new());
    stop(&store, id, "host:a:free", &|| {
        let stops = store.stopped_job_ids(id).unwrap().len();
        let pending = store.pending_until(id).unwrap().is_some();
        seen.borrow_mut().push((stops, pending));
    })
    .unwrap();
    assert_eq!(*seen.borrow(), [(0, false), (1, true)]);

    // The two are one write: with no trigger there is no stop.
    let (id, _) = building(&store, "two");
    store
        .conn
        .execute_batch(
            "CREATE TEMP TRIGGER cut BEFORE INSERT ON park_untils
             BEGIN SELECT RAISE(ABORT, 'cut off'); END",
        )
        .unwrap();
    stop(&store, id, "host:a:free", &|| {}).unwrap_err();
    assert!(store.stopped_job_ids(id).unwrap().is_empty());
}

#[test]
fn a_stop_that_records_nothing_keeps_the_pending_until() {
    let (store, _clock) = store();
    let (id, _) = building(&store, "one");
    let until = store
        .check_until(id, "flywheel", "host:a:free", &["a".to_string()])
        .unwrap();
    store.set_until(id, "flywheel", &until).unwrap();
    let failed = stop_jobs(
        &store,
        id,
        &Some("flywheel".to_string()),
        "drain",
        UntilArg {
            trigger: Some("deploy:done"),
            hosts: &[],
        },
        None,
        &|_| Err(crate::conductor::ConductorError::Missing("a host")),
    );
    assert!(failed.is_err());
    assert_eq!(
        store.pending_until(id).unwrap().as_deref(),
        Some("host:a:free")
    );
    assert_eq!(held(&store), 0);
}
