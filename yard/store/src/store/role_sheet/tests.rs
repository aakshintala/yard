//! A role's state and cause, its running and queued jobs, what a job's
//! subject reads as, and the total of its threads with the owner.

use std::sync::Arc;
use std::time::Duration;

use super::*;
use crate::store::alerts::{AlertKind, Raise};
use crate::store::cards::Card;
use crate::store::testing::new_ticket;
use crate::store::{Activating, Ended, Exit, NewPost, PostKind, Started};
use crate::values::clock::fake::FakeClock;

const ROLE: &str = "flywheel";

#[test]
fn running_jobs_cost_is_bounded_by_open_work() {
    fn cost(history: i64) -> (usize, usize) {
        let (mut store, _) = store();
        store
            .conn
            .execute(
                "WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM n WHERE x < ?1)
             INSERT INTO activations (role, subject_kind, state, end_reason, queued_at, ended_at)
             SELECT 'other', 'improve', 'ended', 'settled', x, x FROM n",
                [history],
            )
            .unwrap();
        let work = crate::store::testing::count_work(&mut store);
        assert!(store.running_jobs(ROLE).unwrap().is_empty());
        work.taken()
    }
    let small = cost(1_000);
    let large = cost(10_000);
    assert!(
        large.1 <= small.1 * 12 / 10 + 1,
        "small={small:?}, large={large:?}"
    );
}

fn store() -> (Store, Arc<FakeClock>) {
    let (store, clock) = crate::store::testing::store();
    let mut routing = crate::store::testing::routing();
    // All reachable, so an alert goes to its role and not to the owner.
    for role in ["surveyor", "flywheel", "switchyard"] {
        let activating = Activating {
            wake_on: Vec::new(),
            max_parallel: 30,
            max_tokens_per_day: Some(1_000_000),
            improve_every_hours: 0,
            always_max_bytes: 8000,
        };
        routing.activating.insert(role.to_string(), activating);
    }
    let store = store.with_routing(routing);
    store.runner_up.set(true);
    (store, clock)
}

fn post(store: &Store, sender: &str, to: &str, body: &str) -> i64 {
    store
        .new_post(&NewPost {
            sender: sender.to_string(),
            addressee: Some(to.to_string()),
            kind: PostKind::Post,
            ticket: None,
            reply_to: None,
            body: body.to_string(),
        })
        .unwrap()
        .id
}

fn queue(store: &Store, subject: &str) -> i64 {
    let subject = Subject::parse(subject).unwrap();
    store.start_activation(ROLE, subject, "owner").unwrap().id
}

fn start(store: &Store, id: i64) {
    let started = Started {
        key: format!("A-{id}"),
        ..Started::default()
    };
    store.mark_running(id, &started).unwrap();
}

fn end(store: &Store, id: i64, exit: Exit) {
    store.end_activation(id, exit, &Ended::default()).unwrap();
}

fn jobs(state: RoleState, cause: Option<StuckCause>, idle_since: Option<i64>) -> RoleJobs {
    RoleJobs {
        state,
        cause,
        idle_since: idle_since.map(Timestamp),
    }
}

#[test]
fn each_state_and_cause_and_the_last_outcome_wins_over_the_wait() {
    let (store, clock) = store();
    let now = || store.role_jobs(ROLE).unwrap();
    let minutes = |n: u64| clock.advance(Duration::from_secs(n * 60));
    // No job has ever ended: idle with no time.
    assert_eq!(now(), jobs(RoleState::Idle, None, None));

    let ids: Vec<i64> = (1..=5)
        .map(|n| {
            queue(
                &store,
                &format!("post:{}", post(&store, "owner", "design", &n.to_string())),
            )
        })
        .collect();
    minutes(10);
    assert_eq!(now(), jobs(RoleState::Idle, None, None));
    clock.advance(Duration::from_millis(1));
    let waited = Some(StuckCause::Waited);
    assert_eq!(now(), jobs(RoleState::Stuck, waited, None));

    // Running is working, with no cause, whatever else waits.
    start(&store, ids[0]);
    assert_eq!(now(), jobs(RoleState::Working, None, None));

    // Jobs still wait over ten minutes: the outcome is the cause.
    end(&store, ids[0], Exit::Job { succeeded: false });
    assert_eq!(
        now(),
        jobs(RoleState::Stuck, Some(StuckCause::Failed), None)
    );
    minutes(1);
    start(&store, ids[1]);
    end(&store, ids[1], Exit::Timeout);
    assert_eq!(
        now(),
        jobs(RoleState::Stuck, Some(StuckCause::Timeout), None)
    );

    // A good end leaves the wait as the cause.
    minutes(1);
    start(&store, ids[2]);
    end(&store, ids[2], Exit::Stopped);
    assert_eq!(now(), jobs(RoleState::Stuck, waited, None));

    // With nothing left waiting it is idle since the newest end.
    for id in &ids[3..] {
        minutes(1);
        start(&store, *id);
        end(&store, *id, Exit::Stopped);
    }
    let ended = store.now().0;
    minutes(5);
    assert_eq!(now(), jobs(RoleState::Idle, None, Some(ended)));
}

#[test]
fn running_jobs_are_oldest_first_and_queued_ones_are_counted() {
    let (store, clock) = store();
    let ids: Vec<i64> = ["First", "Second", "Third", "Fourth"]
        .iter()
        .map(|body| {
            queue(
                &store,
                &format!("post:{}", post(&store, "owner", "design", body)),
            )
        })
        .collect();
    assert_eq!(store.queued_jobs(ROLE).unwrap(), 4);
    for id in [ids[2], ids[0]] {
        clock.advance(Duration::from_secs(1));
        start(&store, id);
    }
    let running = store.running_jobs(ROLE).unwrap();
    let read: Vec<(&str, i64)> = running
        .iter()
        .map(|job| (job.subject.as_str(), job.started_at.0))
        .collect();
    assert_eq!(read, [("Third", 2_000), ("First", 3_000)]);
    assert_eq!(store.queued_jobs(ROLE).unwrap(), 2);
    assert_eq!(store.running_jobs("switchyard").unwrap(), []);
    assert_eq!(store.queued_jobs("switchyard").unwrap(), 0);
}

/// The words and links of the one job of `subject`, run and then ended.
fn words(store: &Store, subject: &str) -> (String, Option<TicketId>, Option<i64>) {
    let id = queue(store, subject);
    start(store, id);
    let mut running = store.running_jobs(ROLE).unwrap();
    assert_eq!(running.len(), 1);
    end(store, id, Exit::Stopped);
    let job = running.remove(0);
    (job.subject, job.ticket, job.post)
}

#[test]
fn a_jobs_subject_reads_as_its_ticket_thread_post_or_promise() {
    let (store, _) = store();
    let ticket = store
        .new_ticket(&new_ticket("Pull down to refresh", &[]))
        .unwrap()
        .id;
    let thread = post(&store, "owner", "design", "Which lanes\nmore detail");
    let said = |text: &str, ticket, post| (text.to_string(), ticket, post);
    assert_eq!(
        words(&store, &format!("topic:{thread}")),
        said("Which lanes", None, Some(thread))
    );
    assert_eq!(
        words(&store, &format!("post:{thread}")),
        said("Which lanes", None, Some(thread))
    );
    assert_eq!(
        words(&store, &format!("due:P-{thread}")),
        said("Which lanes", None, Some(thread))
    );

    let on_ticket = store
        .new_post(&NewPost {
            sender: "owner".to_string(),
            addressee: Some("design".to_string()),
            kind: PostKind::Post,
            ticket: Some(ticket),
            reply_to: None,
            body: "About it".to_string(),
        })
        .unwrap()
        .id;
    // Being on a ticket does not make a thread, post or promise its job.
    for subject in ["post:", "topic:", "due:P-"] {
        assert_eq!(
            words(&store, &format!("{subject}{on_ticket}")),
            said("About it", None, Some(on_ticket)),
            "{subject}"
        );
    }
    let on_close = store
        .add_commitment(ROLE, &format!("ticket:{ticket}:closed"), "Tell design", 30)
        .unwrap();
    assert_eq!(
        words(&store, &format!("due:{}", on_close.id)),
        said("Tell design", None, None)
    );
    assert_eq!(
        words(&store, &format!("due:{ticket}")),
        said(
            &format!("{ticket} Pull down to refresh"),
            Some(ticket),
            None
        )
    );

    let promise = store
        .add_commitment(ROLE, "in:5m", "Water the plants\nevery one", 30)
        .unwrap();
    assert_eq!(
        words(&store, &format!("due:{}", promise.id)),
        said("Water the plants", None, None)
    );
    assert_eq!(
        words(&store, "improve"),
        said("Its improvement work", None, None)
    );

    let long = post(&store, "owner", "design", &"é".repeat(70));
    let title = store.topic_head(long).unwrap().title();
    let (text, ..) = words(&store, &format!("topic:{long}"));
    assert_eq!(text, fit_headline(&title));
    assert!(text.len() <= 140);
}

#[test]
fn a_repeating_promises_fire_reads_as_the_promise() {
    let (store, _) = store();
    store
        .add_repeating_commitment(
            ROLE,
            "ticket:*:new",
            "Size it\nthen say so",
            30,
            Some(1_000_000),
        )
        .unwrap();
    // The new ticket fires it, and the due post is on that ticket.
    store.new_ticket(&new_ticket("One", &[])).unwrap();
    let queued = store.activations(Some(ROLE), None).unwrap();
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].subject().unwrap().wake, Some(Wake::Fire));
    assert!(queued[0].ticket.is_some());
    start(&store, queued[0].id);
    let running = store.running_jobs(ROLE).unwrap();
    assert_eq!(running[0].subject, "Size it");
    assert_eq!((running[0].ticket, running[0].post), (None, None));
}

fn alert(store: &Store, kind: AlertKind, key: &str) -> i64 {
    store
        .raise_alert(Raise {
            kind,
            key: key.to_string(),
            card: Card {
                first: format!("Card of {key}"),
                means: "Something waits.".to_string(),
                act: vec!["Look at it.".to_string()],
                controls: Vec::new(),
                evidence: Vec::new(),
                detail: None,
                key: None,
            },
            ticket: None,
            subject: None,
            away: None,
        })
        .unwrap()
        .unwrap()
        .id
}

#[test]
fn a_sweep_reads_as_what_it_covers() {
    let (store, _) = store();
    let host = alert(&store, AlertKind::Host, "host:box");
    let ci = alert(&store, AlertKind::CiQueued, "ci:widgets");
    let cap = alert(&store, AlertKind::TokenCap, "cap:design");
    let parked = post(&store, "yardd", "design", "A ticket waits");
    store.alert_record(parked, "park", 1).unwrap();
    let unknown = post(&store, "yardd", "design", "Something odd");

    // A sweep's members are frozen rows, whoever each was sent to.
    let sweep = |boundary: i64, members: &[i64]| {
        store
            .conn
            .execute(
                "INSERT INTO alert_batches (role, sweep_at) VALUES (?1, ?2)",
                params![ROLE, boundary],
            )
            .unwrap();
        let batch = store.conn.last_insert_rowid();
        for member in members {
            store
                .conn
                .execute(
                    "INSERT OR IGNORE INTO alert_delivery (post, role)
                     SELECT id, addressee FROM posts WHERE id = ?1",
                    params![member],
                )
                .unwrap();
            store
                .conn
                .execute(
                    "INSERT INTO alert_batch_members (batch, post) VALUES (?1, ?2)",
                    params![batch, member],
                )
                .unwrap();
        }
        words(&store, &format!("alerts:{batch}"))
    };
    assert_eq!(
        sweep(600_000, &[host, ci, cap, parked, unknown]),
        (
            "Checking hosts, GitHub and CI, token caps, stopped tickets".to_string(),
            None,
            None
        )
    );
    let lone = post(&store, "yardd", "design", "A lone oddity");
    assert_eq!(
        sweep(1_200_000, &[lone]),
        ("A lone oddity".to_string(), None, Some(lone))
    );
}

#[test]
fn the_thread_total_counts_every_thread_with_the_owner_answered_or_resolved() {
    let (store, _) = store();
    assert_eq!(store.role_thread_total(ROLE).unwrap(), 0);
    let threads: Vec<i64> = (0..25)
        .map(|n| post(&store, "owner", ROLE, &format!("Thread {n}")))
        .collect();
    // Not the owner's, so not one of them.
    post(&store, "switchyard", ROLE, "Between roles");
    assert_eq!(store.role_thread_total(ROLE).unwrap(), 25);
    for root in &threads[..5] {
        store
            .new_post(&NewPost {
                sender: ROLE.to_string(),
                addressee: None,
                kind: PostKind::Post,
                ticket: None,
                reply_to: Some(*root),
                body: "Done.".to_string(),
            })
            .unwrap();
    }
    store.resolve_topic(threads[0], "yardd", None).unwrap();
    assert_eq!(store.role_thread_total(ROLE).unwrap(), 25);
}
