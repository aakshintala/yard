//! Yard-facing store scenarios. Edit for integration coverage, not SQL invariants.

use crate::ports::clock::fake::FakeClock;
use crate::store::Store;
use crate::store::testing::count_operation;
use crate::testing::TempDir;
use crate::types::Timestamp;
use std::sync::Arc;

#[test]
fn registration_cleanup_preserves_placement_history_semantics() {
    use crate::service::hosts::{forgotten_on, moved_from};
    use crate::store::{NewTicket, TicketKind};
    use crate::types::Tier;
    let dir = TempDir::new("work", "placement-cases");
    let store = Store::open(
        &dir.join("store.db"),
        Arc::new(FakeClock::new(Timestamp(0))),
    )
    .unwrap();
    let ticket = || {
        store
            .new_ticket(&NewTicket {
                github_issue: None,
                repo: "example/yard".into(),
                title: "case".into(),
                body: String::new(),
                kind: TicketKind::Task,
                internal: false,
                blocked_by: Vec::new(),
                tier: Tier::Normal,
            })
            .unwrap()
            .id
    };
    let event = |id, name, payload| {
        store.append_event(id, name, &payload).unwrap();
    };
    let forgotten = ticket();
    event(forgotten, "placed", serde_json::json!({"host":"target"}));
    event(
        forgotten,
        "parked",
        serde_json::json!({"reason":"host_lost"}),
    );
    let moved = ticket();
    event(moved, "placed", serde_json::json!({"host":"target"}));
    event(
        moved,
        "placement.moved",
        serde_json::json!({"from":"target","to":"other"}),
    );
    let back = ticket();
    event(back, "placed", serde_json::json!({"host":"target"}));
    event(
        back,
        "placement.moved",
        serde_json::json!({"from":"target","to":"other"}),
    );
    event(
        back,
        "placement.moved",
        serde_json::json!({"from":"other","to":"target"}),
    );
    let replaced = ticket();
    event(replaced, "placed", serde_json::json!({"host":"target"}));
    event(
        replaced,
        "parked",
        serde_json::json!({"reason":"host_lost"}),
    );
    event(replaced, "placed", serde_json::json!({"host":"other"}));
    let placed_again = ticket();
    event(placed_again, "placed", serde_json::json!({"host":"target"}));
    event(
        placed_again,
        "parked",
        serde_json::json!({"reason":"host_lost"}),
    );
    event(placed_again, "placed", serde_json::json!({"host":"target"}));
    let moved_then_forgotten = ticket();
    event(
        moved_then_forgotten,
        "placed",
        serde_json::json!({"host":"other"}),
    );
    event(
        moved_then_forgotten,
        "placement.moved",
        serde_json::json!({"from":"other", "to":"target"}),
    );
    event(
        moved_then_forgotten,
        "parked",
        serde_json::json!({"reason":"host_lost"}),
    );
    let closed = ticket();
    event(closed, "placed", serde_json::json!({"host":"target"}));
    event(closed, "parked", serde_json::json!({"reason":"host_lost"}));
    crate::store::testing::connection(&store)
        .execute(
            "UPDATE tickets SET state = 'closed' WHERE id = ?1",
            [closed.0],
        )
        .unwrap();
    assert_eq!(
        forgotten_on(&store, "target").unwrap(),
        [forgotten, moved_then_forgotten, closed]
    );
    assert_eq!(moved_from(&store, "target").unwrap(), [moved]);
}

#[test]
fn registration_placement_scans_do_not_grow_with_closed_tickets() {
    use crate::service::hosts::{forgotten_on, moved_from};
    use crate::store::{NewTicket, TicketKind};
    use crate::types::Tier;
    let dir = TempDir::new("work", "registration-placement");
    let mut store = Store::open(
        &dir.join("store.db"),
        Arc::new(FakeClock::new(Timestamp(0))),
    )
    .unwrap();
    let add = |store: &Store, count| {
        for _ in 0..count {
            let ticket = store
                .new_ticket(&NewTicket {
                    github_issue: None,
                    repo: "example/yard".into(),
                    title: "closed".into(),
                    body: String::new(),
                    kind: TicketKind::Task,
                    internal: false,
                    blocked_by: Vec::new(),
                    tier: Tier::Normal,
                })
                .unwrap();
            store
                .append_event(ticket.id, "placed", &serde_json::json!({"host": "target"}))
                .unwrap();
            crate::store::testing::connection(store)
                .execute(
                    "UPDATE tickets SET state = 'closed' WHERE id = ?1",
                    [ticket.id.0],
                )
                .unwrap();
        }
    };
    let measure = |store: &mut Store| {
        let work = count_operation(store);
        assert!(forgotten_on(store, "target").unwrap().is_empty());
        assert!(moved_from(store, "target").unwrap().is_empty());
        work.taken()
    };
    add(&store, 10);
    let baseline = measure(&mut store);
    add(&store, 90);
    let larger = measure(&mut store);
    eprintln!("closed tickets: baseline={baseline:?}, larger={larger:?}");
    assert_eq!(
        larger.selects, baseline.selects,
        "baseline={baseline:?}, larger={larger:?}"
    );
    assert!(
        larger.steps * 5 <= baseline.steps * 6,
        "baseline={baseline:?}, larger={larger:?}"
    );
    let id = store
        .new_ticket(&NewTicket {
            github_issue: None,
            repo: "example/yard".into(),
            title: "history".into(),
            body: String::new(),
            kind: TicketKind::Task,
            internal: false,
            blocked_by: Vec::new(),
            tier: Tier::Normal,
        })
        .unwrap()
        .id;
    store
        .append_event(id, "placed", &serde_json::json!({"host":"target"}))
        .unwrap();
    for _ in 0..10 {
        store
            .append_event(id, "unrelated", &serde_json::json!({}))
            .unwrap();
    }
    let baseline = measure(&mut store);
    for _ in 0..90 {
        store
            .append_event(id, "unrelated", &serde_json::json!({}))
            .unwrap();
    }
    let larger = measure(&mut store);
    eprintln!("unrelated events: baseline={baseline:?}, larger={larger:?}");
    assert_eq!(
        larger.selects, baseline.selects,
        "baseline={baseline:?}, larger={larger:?}"
    );
    assert!(
        larger.steps * 5 <= baseline.steps * 6,
        "baseline={baseline:?}, larger={larger:?}"
    );
}
