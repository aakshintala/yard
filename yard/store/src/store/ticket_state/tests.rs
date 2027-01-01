//! The kept state against a full fold of the same events, through every way a
//! store writes, fails, reopens or changes version.

use std::sync::Arc;

use rusqlite::params;
use serde_json::{Value, json};

use super::*;
use crate::store::testing::hermetic::TempDir;
use crate::store::testing::{count_operation, new_ticket, ticket};
use crate::values::clock::SystemClock;
#[path = "../../../../values/src/values/position/fold/tests/corpus.rs"]
mod corpus;
use corpus::corpus;

const NEVER: &dyn Fn() -> bool = &|| false;

fn open(dir: &TempDir) -> Store {
    Store::open(&dir.join("yard.db"), Arc::new(SystemClock)).unwrap()
}

/// The names and payloads of one event of every kind.
fn every_event() -> Vec<(String, Value)> {
    corpus()
        .iter()
        .map(|event| match event {
            Event::Other { name, payload } => (name.clone(), payload.clone()),
            event => {
                let mut value = serde_json::to_value(event).unwrap();
                let name = value["name"].as_str().unwrap().to_string();
                (name, value["payload"].take())
            }
        })
        .collect()
}

fn differs(store: &Store, ticket: TicketId) -> Vec<String> {
    let check = store.check_states(Some(ticket), NEVER).unwrap();
    check.differs.into_iter().map(|found| found.why).collect()
}

fn assert_kept(store: &Store, ticket: TicketId) {
    assert_eq!(differs(store, ticket), Vec::<String>::new());
}

fn edited(store: &Store, ticket: TicketId) {
    store
        .append_event(ticket, "ticket.edited", &json!({"by": "owner"}))
        .unwrap();
}

/// A `claim.done` that does not parse.
fn malformed(store: &Store, ticket: TicketId) {
    store
        .append_event(ticket, "claim.done", &json!({"bogus": 1}))
        .unwrap();
}

/// Everything kept of every ticket, as text.
fn rows(store: &Store) -> String {
    let mut all = String::new();
    for sql in [
        "SELECT json_array(ticket, seq, record, state, bad_seq, bad_name, bad_reason, rebuild)
         FROM ticket_state ORDER BY ticket",
        "SELECT json_array(ticket, collection, ordinal, key, value)
         FROM ticket_state_members ORDER BY ticket, collection, ordinal",
        "SELECT json_array(ticket, state) FROM ticket_counted_state ORDER BY ticket",
        "SELECT json_array(ticket, collection, ordinal, key, value)
         FROM ticket_counted_members ORDER BY ticket, collection, ordinal",
        "SELECT json_array(version) FROM ticket_state_version",
    ] {
        let mut statement = store.conn.prepare(sql).unwrap();
        for row in statement
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap()
        {
            all.push_str(&row.unwrap());
            all.push('\n');
        }
    }
    all
}

/// Store events without the code that keeps the state, `count` of them.
fn unkept(store: &Store, ticket: TicketId, count: usize) {
    let events = every_event();
    let mut insert = store
        .conn
        .prepare("INSERT INTO events (ticket_id, name, payload, at) VALUES (?1, ?2, ?3, 1)")
        .unwrap();
    let stops = |name: &str| crate::store::parks::STOP_RECORDS.contains(&name);
    let others = events.iter().filter(|(name, _)| !stops(name));
    let once = events.iter().filter(|(name, _)| stops(name));
    for (name, payload) in once.chain(others.cycle()).take(count) {
        insert
            .execute(params![ticket.0, name, payload.to_string()])
            .unwrap();
    }
}

#[test]
fn the_state_after_each_append_is_a_full_fold() {
    let dir = TempDir::new("store", "kept-each");
    let store = open(&dir);
    let id = ticket(&store, "kept", &[]).id;
    let events = every_event();
    // Forward, then in reverse, so that events also meet what later ones left.
    for (name, payload) in events.iter().chain(events.iter().rev()) {
        store.append_event(id, name, payload).unwrap();
        assert_eq!(differs(&store, id), Vec::<String>::new(), "after {name}");
    }
    let before = rows(&store);
    drop(store);

    let again = open(&dir);
    assert_eq!(rows(&again), before);
    assert_kept(&again, id);
}

/// A review that stops or starts to count changes the state the conductor
/// chooses work by at once: read as counting when it does not, a head would
/// merge unreviewed.
#[test]
fn the_counted_state_holds_only_the_reviews_that_count() {
    use crate::store::{REVIEW_ASKED_AGAIN, REVIEW_WORKER, ReceiptAnswer, ReviewAnswer};
    use crate::values::ids::CommitSha;
    use crate::values::runner::JobKind;

    let store = crate::store::testing::store().0;
    let id = ticket(&store, "counted", &[]).id;
    // How many reviews count, in a state that is a fold of what counts.
    let counted = |step: &str| {
        let mut fold = EventState::default();
        for row in store.counting(store.events(id).unwrap()).unwrap() {
            fold.advance(&Event::from_row(&row).unwrap());
        }
        let state = store.counted_state(id).unwrap();
        assert!(state == fold, "{step}");
        assert_eq!(differs(&store, id), Vec::<String>::new(), "{step}");
        state.facts.reviewed.len()
    };
    let review = |job: i64, head: &str, by: &str| {
        let payload = json!({"job": job, "review": 1, "commit": head, "findings": [],
                             "kind": "code", "by": by});
        store.append_event(id, "review.done", &payload).unwrap();
    };
    let run = store.start_run(id, "box").unwrap();
    let ordered = |head: &str| {
        let job = store.new_job(run, id, JobKind::Review).unwrap();
        let nonce = store.order_review(&job.key, &CommitSha(head.into()));
        let answer = ReviewAnswer {
            key: job.key,
            nonce: nonce.unwrap(),
            head: head.into(),
        };
        (job.id.0, answer)
    };
    let receive = |answer: &ReviewAnswer| {
        let receipt = store.record_receipt(answer, ReceiptAnswer::Started, "conn", 1);
        receipt.unwrap().unwrap();
    };

    review(900, "c0", "admin");
    assert_eq!(counted("trust off"), 1);
    store.trust_reviews("admin").unwrap();
    assert_eq!(counted("trust on"), 0);
    let (job, answer) = ordered("c1");
    receive(&answer);
    review(job, "c1", REVIEW_WORKER);
    assert_eq!(counted("received"), 1);
    review(901, "c1", "admin");
    assert_eq!(counted("by admin"), 1);
    let (job, answer) = ordered("c2");
    review(job, "c2", REVIEW_WORKER);
    assert_eq!(counted("no receipt yet"), 1);
    receive(&answer);
    assert_eq!(counted("late receipt"), 2);
    let asked = json!({"commit": "c1", "epoch": 1});
    store.append_event(id, REVIEW_ASKED_AGAIN, &asked).unwrap();
    assert_eq!(counted("asked again"), 1);
    for (name, payload) in every_event() {
        store.append_event(id, &name, &payload).unwrap();
        counted(&name);
    }
    store.rebuild_states(Some(id)).unwrap();
    counted("rebuilt");
}

#[test]
fn a_rollback_or_a_savepoints_undoes_event_and_state_together() {
    let store = crate::store::testing::store().0;
    let id = ticket(&store, "kept", &[]).id;
    edited(&store, id);
    let before = rows(&store);

    let undone: Result<(), StoreError> = store.atomically(|| {
        for (name, payload) in every_event() {
            store.append_event(id, &name, &payload)?;
        }
        assert_ne!(rows(&store), before);
        assert_kept(&store, id);
        Err(StoreError::NoTicket(id))
    });
    assert!(undone.is_err());
    assert_eq!(rows(&store), before);

    // The part of a transaction a savepoint undoes, with the rest kept.
    store
        .atomically(|| {
            edited(&store, id);
            let outer = rows(&store);
            store.conn.execute_batch("SAVEPOINT part")?;
            for (name, payload) in every_event() {
                store.append_event(id, &name, &payload)?;
            }
            store.conn.execute_batch("ROLLBACK TO part; RELEASE part")?;
            assert_eq!(rows(&store), outer);
            Ok::<_, StoreError>(())
        })
        .unwrap();
    assert_eq!(store.events(id).unwrap().len(), 2);
    assert_kept(&store, id);
}

#[test]
fn two_connections_keep_one_state() {
    let dir = TempDir::new("store", "kept-two");
    let (one, two) = (open(&dir), open(&dir));
    let id = ticket(&one, "kept", &[]).id;
    for (at, (name, payload)) in every_event().iter().enumerate() {
        let store = if at % 2 == 0 { &one } else { &two };
        store.append_event(id, name, payload).unwrap();
    }
    assert_kept(&one, id);
    assert_kept(&two, id);
}

/// Another version's state is filled again at `yardd`'s start, whichever is
/// newer. A direct command's append meanwhile is stored, and a read refuses.
#[test]
fn another_versions_state_is_never_read_and_is_filled_at_the_next_start() {
    for version in [VERSION - 1, VERSION + 1] {
        let dir = TempDir::new("store", "kept-version");
        let store = open(&dir);
        let (id, other) = (
            ticket(&store, "kept", &[]).id,
            ticket(&store, "other", &[]).id,
        );
        for (name, payload) in every_event() {
            store.append_event(id, &name, &payload).unwrap();
        }
        store.note_state_checked().unwrap();
        store
            .conn
            .execute("UPDATE ticket_state_version SET version = ?1", [version])
            .unwrap();
        store
            .conn
            .execute("UPDATE ticket_state SET state = '{\"other\":1}'", [])
            .unwrap();

        edited(&store, id);
        assert_eq!(
            store.events(id).unwrap().last().unwrap().name,
            "ticket.edited"
        );
        for ticket in [id, other] {
            let refused = store.facts(ticket).unwrap_err();
            assert!(
                matches!(refused, StoreError::StateNotReady { ticket: Some(t) } if t == ticket),
                "{refused}"
            );
            assert!(refused.to_string().contains("start yardd"), "{refused}");
        }
        assert!(store.rebuild_states(Some(id)).is_err());

        assert_eq!(store.fill_states().unwrap(), 2);
        assert!(store.state_unchecked().unwrap());
        assert_kept(&store, id);
        assert_kept(&store, other);
    }

    // Version 1 kept notice.sent as the last record, hiding the park on a
    // pre-upgrade store even though its event history still has the stop.
    let dir = TempDir::new("store", "kept-notice-upgrade");
    let store = open(&dir);
    let id = ticket(&store, "parked", &[]).id;
    store
        .append_event(
            id,
            "parked",
            &json!({"step": "build", "reason": "head_moved", "seen": "changed", "logs": []}),
        )
        .unwrap();
    let notice = store
        .append_event(
            id,
            "notice.sent",
            &json!({"to": "flywheel", "headline": "Reminder"}),
        )
        .unwrap();
    store
        .conn
        .execute(
            "UPDATE ticket_state SET record = ?1 WHERE ticket = ?2",
            params![notice.seq, id.0],
        )
        .unwrap();
    store
        .conn
        .execute("UPDATE ticket_state_version SET version = 1", [])
        .unwrap();
    drop(store);

    let store = open(&dir);
    assert_eq!(
        store.fill_states().unwrap(),
        1,
        "yardd must rebuild version 1"
    );
    assert_eq!(store.lenient(id).unwrap().record.unwrap().name, "parked");
    assert_kept(&store, id);
}

/// `yardd` rebuilds a ticket that an append of another build marked, before
/// anything reads it, and no other.
#[test]
fn a_ticket_marked_by_another_build_is_rebuilt_alone() {
    let store = crate::store::testing::store().0;
    let (id, other) = (
        ticket(&store, "kept", &[]).id,
        ticket(&store, "other", &[]).id,
    );
    edited(&store, id);
    edited(&store, other);
    let (own, future) = (VERSION, VERSION + 1);
    let set = "UPDATE ticket_state_version SET version = ?1";
    store.conn.execute(set, [future]).unwrap();
    edited(&store, id);
    store.conn.execute(set, [own]).unwrap();

    assert!(matches!(
        store.facts(id),
        Err(StoreError::StateNotReady { .. })
    ));
    store.facts(other).unwrap();
    assert_eq!(store.fill_states().unwrap(), 1);
    assert_kept(&store, id);
}

#[test]
fn a_start_of_the_same_version_replays_nothing() {
    let mut store = crate::store::testing::store().0;
    let id = ticket(&store, "kept", &[]).id;
    edited(&store, id);
    let counted = count_operation(&mut store);
    assert_eq!(store.fill_states().unwrap(), 0);
    let taken = counted.taken();
    assert_eq!((taken.event_rows, taken.writes), (0, 0), "{taken:?}");
}

#[test]
fn a_malformed_event_makes_its_own_ticket_unreadable_and_no_other() {
    let store = crate::store::testing::store().0;
    let (bad, good) = (
        ticket(&store, "bad", &[]).id,
        ticket(&store, "good", &[]).id,
    );
    edited(&store, bad);
    malformed(&store, bad);
    edited(&store, bad);
    malformed(&store, bad);
    edited(&store, good);

    let events = store.events(bad).unwrap();
    assert_eq!(events.len(), 4);
    let folded = Event::from_row(&events[1]).unwrap_err().to_string();
    let same = |store: &Store| match store.facts(bad).unwrap_err() {
        StoreError::BadEvent {
            ticket,
            seq,
            name,
            source,
        } => {
            assert_eq!((ticket, seq), (bad, events[1].seq));
            assert_eq!(name, "claim.done");
            assert_eq!(source.to_string(), folded);
        }
        other => panic!("{other}"),
    };
    same(&store);
    store.facts(good).unwrap();
    // Both give the same `BadEvent`, so the check finds them equal.
    assert_kept(&store, bad);

    // `yardd`'s start fills it the same way.
    store
        .conn
        .execute("UPDATE ticket_state_version SET version = 0", [])
        .unwrap();
    assert_eq!(store.fill_states().unwrap(), 2);
    same(&store);
    store.facts(good).unwrap();
    assert_kept(&store, bad);
}

/// A state that cannot be kept never costs the event: the ticket is marked
/// with the reason, the check names it, and a rebuild clears the mark.
#[test]
fn a_failed_state_update_keeps_the_event_and_marks_the_ticket() {
    let store = crate::store::testing::store().0;
    let id = ticket(&store, "kept", &[]).id;
    edited(&store, id);
    store
        .conn
        .execute("UPDATE ticket_state SET state = 'not json'", [])
        .unwrap();

    edited(&store, id);
    assert_eq!(store.events(id).unwrap().len(), 2);
    let refused = store.facts(id).unwrap_err();
    assert!(
        matches!(&refused, StoreError::BadEvent { name, .. } if name == "ticket.edited"),
        "{refused}"
    );
    let found = differs(&store, id);
    assert!(found[0].contains("marked unreadable"), "{found:?}");
    assert!(found[0].contains("its events read"), "{found:?}");

    assert_eq!(store.rebuild_states(Some(id)).unwrap(), 1);
    assert_kept(&store, id);
    store.facts(id).unwrap();
}

/// A database that fails the write fails it whole, as before.
#[test]
fn a_full_database_fails_the_append() {
    let store = crate::store::testing::store().0;
    let id = ticket(&store, "kept", &[]).id;
    edited(&store, id);
    let pages: i64 = store
        .conn
        .query_row("PRAGMA page_count", [], |row| row.get(0))
        .unwrap();
    store
        .conn
        .query_row(&format!("PRAGMA max_page_count = {pages}"), [], |_| Ok(()))
        .unwrap();
    let before = rows(&store);
    let mut stored = 1;
    let error = loop {
        match store.append_event(id, "ticket.edited", &json!({"by": "o".repeat(2_000)})) {
            Ok(_) => stored += 1,
            Err(error) => break error,
        }
        assert!(stored < 10_000);
    };
    assert!(fails_the_write(&error), "{error}");
    assert_eq!(store.events(id).unwrap().len(), stored);
    assert_kept(&store, id);
    assert!(stored > 1 || rows(&store) == before);
}

#[test]
fn an_unreadable_ticket_is_parked_unparked_and_closed_with_the_same_checks() {
    let store = crate::store::testing::store().0;
    let id = ticket(&store, "bad", &[]).id;
    malformed(&store, id);
    assert!(store.facts(id).is_err());

    let park = json!({"step": "build", "reason": "asked", "seen": "stop"});
    store.append_event(id, "parked", &park).unwrap();
    assert!(store.parked(id).unwrap());

    let no = || Err("not yours".to_string());
    assert!(matches!(
        store.unpark(id, "someone", no),
        Err(StoreError::Refused { .. })
    ));
    assert!(store.parked(id).unwrap());
    store.unpark(id, "owner", || Ok(())).unwrap();
    assert!(!store.parked(id).unwrap());

    let close = |check: &dyn Fn() -> Result<(), String>| {
        let why = json!({"by": "owner", "reason": "done"});
        store.close_or_request(id, None, "close.requested", &why, check)
    };
    assert!(matches!(close(&no), Err(StoreError::Refused { .. })));
    close(&|| Ok(())).unwrap();
    assert!(store.events(id).unwrap().len() >= 4);
    assert!(store.facts(id).is_err());
}

#[test]
fn the_check_names_each_open_ticket_that_differs_and_a_rebuild_mends_it() {
    let store = crate::store::testing::store().0;
    let ids: Vec<TicketId> = (0..4)
        .map(|at| ticket(&store, &format!("t{at}"), &[]).id)
        .collect();
    for id in &ids {
        for (name, payload) in every_event() {
            store.append_event(*id, &name, &payload).unwrap();
        }
    }
    let check = store.check_states(None, NEVER).unwrap();
    assert_eq!((check.checked, check.differs), (4, Vec::new()));

    // One lost a member row, one is behind its events, one is marked though
    // its events read.
    let lost = store
        .conn
        .execute(
            "DELETE FROM ticket_state_members WHERE ticket = ?1",
            [ids[0].0],
        )
        .unwrap();
    assert!(lost > 0);
    unkept(&store, ids[1], 1);
    store
        .conn
        .execute(
            "UPDATE ticket_state SET bad_seq = seq, bad_name = 'x', bad_reason = 'y'
             WHERE ticket = ?1",
            [ids[2].0],
        )
        .unwrap();
    let before = rows(&store);
    let check = store.check_states(None, NEVER).unwrap();
    let named: Vec<TicketId> = check.differs.iter().map(|found| found.ticket).collect();
    assert_eq!((check.checked, named), (4, ids[..3].to_vec()));
    assert_eq!(rows(&store), before);

    assert_eq!(store.rebuild_states(None).unwrap(), 4);
    assert_eq!(store.check_states(None, NEVER).unwrap().differs, []);
    assert!(matches!(
        store.check_states(None, &|| true),
        Err(StoreError::StateCheckStopped)
    ));
}

/// One append does the same work after 400 events of every kind as after
/// 4,000: it neither folds the history nor loads what grew with it. The
/// ticket's stops are the same in both: a park says how many times the ticket
/// stopped for its reason, so it reads the stops and nothing else.
#[test]
fn an_append_costs_the_same_at_400_and_4000_events() {
    let mut worst = Vec::new();
    let mut stores = [400, 4_000].map(|count| {
        let store = crate::store::testing::store().0;
        let id = store.new_ticket(&new_ticket("long", &[])).unwrap().id;
        unkept(&store, id, count);
        store.rebuild_states(None).unwrap();
        (store, id)
    });
    for (name, payload) in every_event() {
        let [small, large] = stores.each_mut().map(|(store, id)| {
            let counted = count_operation(store);
            store.append_event(*id, &name, &payload).unwrap();
            counted.taken()
        });
        if large.steps * 5 > small.steps * 6
            || large.event_rows * 5 > small.event_rows * 6
            || large.selects > small.selects
        {
            worst.push(format!(
                "{name}: steps {} -> {}, event rows {} -> {}, selects {} -> {}",
                small.steps,
                large.steps,
                small.event_rows,
                large.event_rows,
                small.selects,
                large.selects
            ));
        }
    }
    assert!(worst.is_empty(), "{}", worst.join("\n"));
}

/// Histories whose collections grow with every turn and that nothing resets:
/// commits published, commands passed and second reviews approved on head
/// after head, and plans rejected; then the same placement over and over.
/// An unrelated append and a read of where the ticket stands cost the same
/// after 400 events as after 4,000.
#[test]
fn growing_collections_cost_an_append_and_a_read_nothing() {
    let commit = |turn: usize| crate::values::ids::CommitSha(format!("head-{turn}"));
    let job = crate::values::ids::JobId(1);
    let heads = |turn: usize| {
        vec![
            Event::Pushed {
                commit: commit(turn),
            },
            Event::CommandPassed {
                job,
                commit: commit(turn),
                node: "lint".into(),
                receipt: None,
            },
            Event::CommandPassed {
                job,
                commit: commit(0),
                node: "lint".into(),
                receipt: None,
            },
            Event::SecondReviewApproved {
                role: "role".into(),
                head: commit(turn),
            },
            Event::PlanVerified {
                job,
                findings: vec!["again".into()],
                node: None,
            },
        ]
    };
    let placed = corpus()
        .into_iter()
        .find(|event| matches!(event, Event::TicketPlaced { .. }))
        .unwrap();
    let placements = |_: usize| vec![placed.clone()];
    let histories: [&dyn Fn(usize) -> Vec<Event>; 2] = [&heads, &placements];
    for history in histories {
        let [small, large] = [400, 4_000].map(|count| {
            let mut store = crate::store::testing::store().0;
            let id = store.new_ticket(&new_ticket("long", &[])).unwrap().id;
            let events = (0..).flat_map(history).take(count);
            // The head the ticket stands on, set last.
            let adopted = corpus().into_iter().find_map(|event| match event {
                Event::HeadAdopted { .. } => {
                    let mut value = serde_json::to_value(event).unwrap();
                    value["payload"]["commit"] = json!("head-0");
                    Some(value)
                }
                _ => None,
            });
            let events = events.map(|event| serde_json::to_value(event).unwrap());
            for value in events.chain(adopted) {
                store
                    .conn
                    .execute(
                        "INSERT INTO events (ticket_id, name, payload, at) VALUES (?1, ?2, ?3, 1)",
                        params![id.0, value["name"].as_str(), value["payload"].to_string()],
                    )
                    .unwrap();
            }
            store.rebuild_states(None).unwrap();
            let counted = count_operation(&mut store);
            store.append_event(id, "ticket.edited", &json!({})).unwrap();
            let append = counted.taken();
            drop(counted);
            let counted = count_operation(&mut store);
            store.facts_at_head(id).unwrap();
            let read = counted.taken();
            drop(counted);
            // What the scheduler's standing reads go through.
            let counted = count_operation(&mut store);
            crate::store::event_read::lenient_facts(&store, id).unwrap();
            let scheduler = counted.taken();
            assert_eq!(differs(&store, id), Vec::<String>::new());
            [append, read, scheduler]
        });
        for (small, large) in small.into_iter().zip(large) {
            assert!(
                large.steps * 5 <= small.steps * 6 && large.selects <= small.selects,
                "steps {} -> {}, selects {} -> {}",
                small.steps,
                large.steps,
                small.selects,
                large.selects
            );
        }
    }
}

/// The store file the two runs below work on.
fn measured_store() -> std::path::PathBuf {
    let path = crate::store::testing::hermetic::opt_in("YARD_FILL_STORE");
    path.expect("YARD_FILL_STORE names a store file").into()
}

/// Seeds a store of the live one's size at `YARD_FILL_STORE`, for the
/// measurement below: 190,578 events with 36 MB of payload on 2,624 tickets,
/// 11,528 of them on one, and no state kept.
#[test]
#[ignore = "writes a store of live size for the measurement below"]
fn seed_a_store_of_live_size() {
    const TICKETS: usize = 2_624;
    const EVENTS: usize = 190_578;
    const LONGEST: usize = 11_528;
    const PAYLOAD: usize = 36_000_000;
    let path = measured_store();
    assert!(!path.exists(), "seeds only a new file");
    let store = Store::open(&path, Arc::new(SystemClock)).unwrap();
    let events = every_event();
    let tx = store.transaction().unwrap();
    let ids: Vec<TicketId> = (0..TICKETS)
        .map(|at| ticket(&store, &format!("t{at}"), &[]).id)
        .collect();
    let mut insert = store
        .conn
        .prepare("INSERT INTO events (ticket_id, name, payload, at) VALUES (?1, ?2, ?3, 1)")
        .unwrap();
    let (mut stored, mut bytes) = (0, 0);
    for (at, id) in ids.iter().enumerate() {
        let rest = EVENTS - LONGEST;
        let count = match at {
            0 => LONGEST,
            _ => rest / (TICKETS - 1) + usize::from(at <= rest % (TICKETS - 1)),
        };
        for (name, payload) in events.iter().cycle().skip(at).take(count) {
            stored += 1;
            // An event of no known kind takes up what the others leave.
            let mut payload = payload.to_string();
            let due = (PAYLOAD * stored / EVENTS).saturating_sub(bytes + payload.len());
            if name == "ticket.edited" || due > 4_000 {
                payload = json!({"by": "owner", "note": "x".repeat(due)}).to_string();
            }
            let name = if due > 4_000 { "ticket.edited" } else { name };
            bytes += payload.len();
            insert.execute(params![id.0, name, payload]).unwrap();
        }
    }
    drop(insert);
    store
        .conn
        .execute("UPDATE ticket_state_version SET version = 0", [])
        .unwrap();
    tx.commit().unwrap();
    println!("seeded {TICKETS} tickets, {stored} events, {bytes} bytes of payload");
}

/// What `yardd`'s first start on `YARD_FILL_STORE` takes: any migration still
/// to run, and the fill. It changes the file, so give it a copy:
/// `YARD_FILL_STORE=<copy> cargo test --release --lib -- --ignored
/// --nocapture --exact store::ticket_state::tests::time_a_fill`.
#[test]
#[ignore = "measures a store file named by hand"]
fn time_a_fill() {
    let path = measured_store();
    assert!(path.exists(), "a copied store file");
    // A migration writes its pre-migration copy here, not beside the store.
    let backups = TempDir::new("time-a-fill", "backups");
    let started = std::time::Instant::now();
    let store = Store::open_backed_up(&path, Arc::new(SystemClock), &backups).unwrap();
    let migrated = started.elapsed();
    let filled = store.fill_states().unwrap();
    let all = started.elapsed();
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let peak = status.lines().find(|line| line.starts_with("VmHWM"));
    println!(
        "opened and migrated in {migrated:?}; filled {filled} tickets in {:?}",
        all - migrated
    );
    println!(
        "peak memory of the process: {}",
        peak.unwrap_or("not known here")
    );
    let started = std::time::Instant::now();
    let check = store.check_states(None, NEVER).unwrap();
    println!(
        "checked {} open tickets in {:?}; {} differ",
        check.checked,
        started.elapsed(),
        check.differs.len()
    );
}
