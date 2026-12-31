use super::machines::{MachineCapacity, MachineCost, MachineRun, RentedMachine};
use super::*;
use crate::store::testing;
use crate::values::clock::SystemClock;
use std::sync::Arc;

fn machine() -> RentedMachine {
    RentedMachine {
        id: 0,
        host: "rental".into(),
        service: "example".into(),
        service_id: None,
        label: "yard-rental".into(),
        wanted: "up".into(),
        why: "work".into(),
        setup_step: None,
        leaving_step: None,
        question: "Q-1".into(),
        size: "small".into(),
        hourly_price: 0.1,
        storage_price: 2.0,
        plan: "basic".into(),
        monthly_limit: 40.0,
        gone: false,
    }
}

#[test]
fn records_yes_operations_capacity_cost_and_history() {
    let (s, _) = testing::store();
    let mut m = machine();
    assert!(matches!(
        s.update_rented_machine(&m),
        Err(StoreError::Sqlite(rusqlite::Error::QueryReturnedNoRows))
    ));
    m.id = s.create_rented_machine(&m).unwrap();
    assert_eq!(s.rented_machine(m.id).unwrap(), Some(m.clone()));
    m.service_id = Some("provider-1".into());
    m.setup_step = Some("joined".into());
    m.leaving_step = Some("drained".into());
    m.wanted = "stopped".into();
    m.why = "idle".into();
    m.monthly_limit = 90.0;
    s.update_rented_machine(&m).unwrap();
    assert_eq!(s.rented_machine(m.id).unwrap().unwrap().monthly_limit, 40.0);
    s.update_machine_yes(&m).unwrap();
    assert_eq!(s.rented_machine(m.id).unwrap(), Some(m.clone()));
    let op = s.begin_machine_op(m.id, "make", "random-1", 123).unwrap();
    assert!(s.begin_machine_op(m.id, "start", "random-2", 124).is_err());
    assert_eq!(s.machine_ops(m.id).unwrap()[0].key, "random-1");
    s.answer_machine_op(op, "accepted", 125).unwrap();
    assert!(s.answer_machine_op(op, "another", 126).is_err());
    assert_eq!(
        s.machine_ops(m.id).unwrap()[0].answer.as_deref(),
        Some("accepted")
    );
    s.begin_machine_op(m.id, "stop", "random-2", 127).unwrap();
    let capacity = MachineCapacity {
        lanes: Some(2),
        repos: vec!["example/widgets".into()],
        system: Some("linux".into()),
    };
    s.put_machine_capacity(m.id, &capacity).unwrap();
    assert_eq!(s.machine_capacity(m.id).unwrap(), Some(capacity));
    let cost = MachineCost {
        month: "2026-12".into(),
        service_cost: Some(3.5),
        told: true,
    };
    s.put_machine_cost(m.id, &cost).unwrap();
    assert_eq!(s.machine_cost(m.id, "2026-12").unwrap(), Some(cost));
    assert!(s.create_rented_machine(&machine()).is_err());
    m.gone = true;
    s.update_rented_machine(&m).unwrap();
    let next = s.create_rented_machine(&machine()).unwrap();
    assert_ne!(next, m.id);
    assert_eq!(s.rented_machines_for_host("rental").unwrap().len(), 2);
    assert_eq!(s.machine_ops(m.id).unwrap().len(), 2);
}

#[test]
fn priced_spans_split_across_utc_month_and_price_change() {
    let (s, _) = testing::store();
    let id = s.create_rented_machine(&machine()).unwrap();
    // 2026-12-31 23:59 UTC, 2027-01-01 00:00 and 00:01.
    let start = 1_798_761_540_000;
    let boundary = 1_798_761_600_000;
    let end = 1_798_761_660_000;
    let run = s.begin_machine_run(id, start, 0.1).unwrap();
    assert!(s.begin_machine_run(id, start, 0.1).is_err());
    let next = s.change_machine_run_price(id, run, boundary, 0.2).unwrap();
    s.end_machine_run(next, end).unwrap();
    let december = s
        .machine_runs_between(id, start - 60_000, boundary)
        .unwrap();
    let january = s.machine_runs_between(id, boundary, end + 60_000).unwrap();
    assert_eq!(
        december,
        vec![MachineRun {
            id: run,
            machine: id,
            started_at: start,
            ended_at: Some(boundary),
            hourly_price: 0.1
        }]
    );
    assert_eq!(
        january,
        vec![MachineRun {
            id: next,
            machine: id,
            started_at: boundary,
            ended_at: Some(end),
            hourly_price: 0.2
        }]
    );
    let second = s
        .create_rented_machine(&RentedMachine {
            host: "another".into(),
            ..machine()
        })
        .unwrap();
    let continuous = s.begin_machine_run(second, start, 0.3).unwrap();
    for (from, until) in [(boundary, boundary), (boundary + 1, boundary - 1)] {
        assert!(
            s.machine_runs_between(second, from, until)
                .unwrap()
                .is_empty()
        );
    }
    s.end_machine_run(continuous, end).unwrap();
    for (from, until) in [(boundary, boundary), (boundary + 1, boundary - 1)] {
        assert!(
            s.machine_runs_between(second, from, until)
                .unwrap()
                .is_empty()
        );
    }
    assert_eq!(
        s.machine_runs_between(second, start, boundary).unwrap()[0].ended_at,
        Some(boundary)
    );
    assert_eq!(
        s.machine_runs_between(second, boundary, end).unwrap()[0].started_at,
        boundary
    );
}

#[test]
fn open_intent_survives_restart_and_columns_exclude_secrets() {
    let dir = testing::temp_path("rented-restart");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("store.db");
    let id;
    {
        let s = Store::open(&path, Arc::new(SystemClock)).unwrap();
        id = s.create_rented_machine(&machine()).unwrap();
        s.begin_machine_op(id, "make", "random-key", 100).unwrap();
        for table in [
            "rented_machines",
            "machine_ops",
            "machine_runs",
            "machine_costs",
            "machine_host_capacity",
        ] {
            let mut stmt = s
                .conn
                .prepare(&format!("PRAGMA table_info({table})"))
                .unwrap();
            let names = stmt
                .query_map([], |r| r.get::<_, String>(1))
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap();
            for name in names {
                assert!(
                    ![
                        "secret",
                        "token",
                        "credential",
                        "password",
                        "private_key",
                        "api_key"
                    ]
                    .iter()
                    .any(|word| name.contains(word)),
                    "{table}.{name}"
                );
            }
        }
    }
    let s = Store::open(&path, Arc::new(SystemClock)).unwrap();
    let ops = s.machine_ops(id).unwrap();
    assert_eq!(ops[0].key, "random-key");
    assert_eq!(ops[0].answer, None);
    assert!(s.begin_machine_op(id, "make", "other", 101).is_err());
    drop(s);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn migration_on_copy_preserves_existing_data() {
    let dir = testing::temp_path("rented-upgrade");
    std::fs::create_dir_all(&dir).unwrap();
    let source = dir.join("source.db");
    let path = dir.join("copy.db");
    let s = Store::open(&source, Arc::new(SystemClock)).unwrap();
    s.new_ticket(&testing::new_ticket("preserved", &[]))
        .unwrap();
    s.conn
        .execute("VACUUM INTO ?1", [path.to_str().unwrap()])
        .unwrap();
    drop(s);
    let s = Store::open(&path, Arc::new(SystemClock)).unwrap();
    s.conn.execute_batch("DROP TABLE machine_host_capacity; DROP TABLE machine_costs; DROP TABLE machine_runs; DROP TABLE machine_ops; DROP TABLE rented_machines; DELETE FROM migrations WHERE name = '202612311202_rented_machines';").unwrap();
    drop(s);
    let s = Store::open_backed_up(&path, Arc::new(SystemClock), &dir.join("backups")).unwrap();
    assert_eq!(s.list_tickets().unwrap().len(), 1);
    let id = s.create_rented_machine(&machine()).unwrap();
    assert_eq!(s.rented_machine(id).unwrap().unwrap().host, "rental");
    drop(s);
    std::fs::remove_dir_all(dir).unwrap();
}
