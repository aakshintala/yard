//! The CPU pressure samples behind `GET /api/system` (repos.md, Amendment
//! 2026-12-12, section 6).

use std::net::{TcpListener, TcpStream};

use super::*;
use crate::gauges::Gauges;
use crate::ports::clock::fake::FakeClock;
use crate::ports::job_runner::remote::Connection;

/// A worker host that disconnects keeps the last reading it sent in its
/// slots; the minutes of its downtime add no samples of it, and the ones it
/// sent while connected stay.
#[test]
fn a_disconnected_worker_adds_no_cpu_samples() {
    let (mut config, _dir) = config("cpu-samples");
    let host = config.hosts.keys().next().unwrap().clone();
    config.hosts.get_mut(&host).unwrap().worker_token = Some(PathBuf::from("token"));
    let clock = Arc::new(FakeClock::new(Timestamp(1_000_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let shared = Arc::new(Shared::new(1));
    let dispatcher = Dispatcher::new(
        config,
        clock.clone(),
        Arc::new(Gap(Mutex::new(None))),
        shared.clone(),
    )
    .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let _peer = listener.accept().unwrap();
    let connection = Arc::new(Connection::new(&host, stream));
    assert!(shared.workers.insert(connection.clone()));
    shared.slots(&host).set_gauges(Some(Gauges {
        cpu_pressure: Some(85),
        ..Default::default()
    }));
    let samples = || {
        store
            .cpu_pressure(&host, Timestamp(0))
            .unwrap()
            .map_or(0, |pressure| pressure.samples)
    };
    dispatcher.read_guards();
    clock.advance(Duration::from_secs(120));
    dispatcher.read_guards();
    assert_eq!(samples(), 2);

    assert!(shared.workers.remove(&connection));
    for _ in 0..5 {
        clock.advance(Duration::from_secs(120));
        dispatcher.read_guards();
    }
    assert_eq!(samples(), 2, "the last reading is not sampled again");
}

/// A slot run granted below the ceiling and refused at its claim after the
/// pressure rose opens `host:<name>:cpu` for its ticket, and the condition
/// closes once the host is back within the ceiling.
#[test]
fn a_claim_refused_for_cpu_pressure_opens_the_hosts_cpu_condition() {
    use crate::gauges::Limit;
    use crate::service::gate::Need;

    let (config, _dir) = config("cpu-claim");
    let host = config.hosts.keys().next().unwrap().clone();
    let clock = Arc::new(FakeClock::new(Timestamp(1_000_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let shared = Arc::new(Shared::new(1));
    let dispatcher = Dispatcher::new(
        config,
        clock.clone(),
        Arc::new(Gap(Mutex::new(None))),
        shared.clone(),
    )
    .unwrap();
    let id = crate::store::testing::ticket(&store, "waiting", &[]).id;
    store
        .append_event(id, "placed", &json!({ "host": host }))
        .unwrap();
    let reading = |pressure| Gauges {
        cpu_pressure: Some(pressure),
        max_cpu_pressure: Some(40),
        ..Default::default()
    };
    let slots = shared.slots(&host);
    slots.set_gauges(Some(reading(10)));
    let run = Need {
        ticket: Some(id),
        repo: "example/widgets".to_string(),
        claim_within: Some(Duration::from_secs(60)),
        ..Need::default()
    };
    assert_eq!(slots.take("run", Duration::ZERO, &run), Ok(1));
    slots.set_gauges(Some(reading(80)));
    assert!(slots.claim("run", Some(7)).is_err());
    assert!(
        slots
            .guarded(Limit::Cpu)
            .is_some_and(|held| held.contains(&id))
    );
    dispatcher.read_guards();
    let open = || format!("{:?}", store.open_conditions().unwrap());
    assert!(open().contains(&format!("host:{host}:cpu")), "{}", open());
    // The hold is still the guard's: it claims once the host is within.
    assert_eq!(slots.number("run"), Some(1));
    slots.set_gauges(Some(reading(20)));
    dispatcher.read_guards();
    assert!(!open().contains(&format!("host:{host}:cpu")), "{}", open());
    assert_eq!(slots.claim("run", Some(7)), Ok(true));
}

/// A real shortage speaks without treating the host as full for other repos.
#[test]
fn repo_disk_shortage_opens_and_closes_without_blocking_other_placement() {
    use crate::gauges::DiskGauge;
    use crate::service::gate::{HeldBack, Need};
    let (mut config, _dir) = config("repo-disk-wait");
    let repo = config.repos["example/widgets"].clone();
    config.repos.insert("example/other".into(), repo);
    let host = config.service.host.clone();
    let clock = Arc::new(FakeClock::new(Timestamp(1_000_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let shared = Arc::new(Shared::new(2));
    let dispatcher =
        Dispatcher::new(config.clone(), clock, Arc::new(Failing), shared.clone()).unwrap();
    let id = ticket(&store, "disk wait", &[]).id;
    store
        .append_event(id, "placed", &json!({"host": host}))
        .unwrap();
    let reading = |free_gb| Gauges {
        disks: vec![DiskGauge {
            path: "lanes".into(),
            free_gb,
            min_free_gb: 20,
            lanes: true,
            unreadable: false,
        }],
        ..Default::default()
    };
    let slots = shared.slots(&host);
    slots.set_gauges(Some(reading(50)));
    let (tx, rx) = std::sync::mpsc::channel();
    let waiting = {
        let slots = slots.clone();
        std::thread::spawn(move || {
            slots.take_noting(
                "waiting",
                Duration::from_secs(10),
                &Need {
                    ticket: Some(id),
                    repo: "example/widgets".into(),
                    disk_gb: 40,
                    ..Need::default()
                },
                &|why| {
                    if matches!(why, HeldBack::Disk { .. } | HeldBack::Full) {
                        tx.send(matches!(why, HeldBack::Full)).unwrap();
                    }
                },
            )
        })
    };
    assert!(!rx.recv_timeout(Duration::from_secs(3)).unwrap());
    dispatcher.read_guards();
    let open = store.open_conditions().unwrap();
    let disk = open
        .iter()
        .find(|c| c.name == format!("host:{host}:disk"))
        .unwrap();
    assert_eq!(disk.tickets, [id]);
    let detail = disk.detail.as_deref().unwrap();
    assert!(
        detail.contains("example/widgets") && detail.contains("50 GB") && detail.contains("60 GB"),
        "{detail}"
    );
    let since = disk.since;
    slots.reserve("other-a", None);
    slots.reserve("other-b", None);
    assert!(rx.recv_timeout(Duration::from_secs(3)).unwrap());
    dispatcher.read_guards();
    assert_eq!(
        store
            .open_conditions()
            .unwrap()
            .iter()
            .find(|c| c.name == format!("host:{host}:disk"))
            .unwrap()
            .since,
        since
    );
    slots.free_key("other-a");
    slots.free_key("other-b");
    let mut new = new_ticket("other repo", &[]);
    new.repo = "example/other".into();
    let other = store.new_ticket(&new).unwrap();
    assert_eq!(
        super::super::place_ready(&store, &config, &shared, &other).unwrap(),
        Ok(host.clone())
    );
    slots.set_gauges(Some(reading(60)));
    assert!(waiting.join().unwrap().is_ok());
    dispatcher.read_guards();
    assert!(
        store
            .open_conditions()
            .unwrap()
            .iter()
            .all(|c| c.name != format!("host:{host}:disk"))
    );
}

/// A restart preserves the alert's age until the shortage ends or a pass
/// establishes that the ticket no longer waits.
#[test]
fn repo_disk_condition_survives_restart() {
    use crate::gauges::DiskGauge;
    use crate::service::gate::{HeldBack, Need};
    let (mut config, _dir) = config("disk-restart");
    config
        .repos
        .get_mut("example/widgets")
        .unwrap()
        .build_free_gb = 40;
    let host = config.service.host.clone();
    let clock = Arc::new(FakeClock::new(Timestamp(1_000_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let shared = Arc::new(Shared::new(1));
    let first = Dispatcher::new(
        config.clone(),
        clock.clone(),
        Arc::new(Failing),
        shared.clone(),
    )
    .unwrap();
    let id = ticket(&store, "disk wait", &[]).id;
    store
        .append_event(id, "placed", &json!({"host": host}))
        .unwrap();
    let reading = |free_gb| Gauges {
        disks: vec![DiskGauge {
            path: "lanes".into(),
            free_gb,
            min_free_gb: 20,
            lanes: true,
            unreadable: false,
        }],
        ..Default::default()
    };
    shared.slots(&host).set_gauges(Some(reading(50)));
    let need = Need {
        ticket: Some(id),
        repo: "example/widgets".into(),
        disk_gb: 40,
        retry_secs: 60,
        ..Default::default()
    };
    assert!(matches!(
        shared.slots(&host).take("check", Duration::ZERO, &need),
        Err(HeldBack::Disk { .. })
    ));
    first.read_guards();
    let since = store.open_conditions().unwrap()[0].since;
    drop(first);
    clock.advance(Duration::from_secs(10));
    let restarted = Arc::new(Shared::new(1));
    let dispatcher = Dispatcher::new(config, clock, Arc::new(Failing), restarted.clone()).unwrap();
    restarted.slots(&host).set_gauges(Some(reading(50)));
    dispatcher.read_guards();
    assert_eq!(store.open_conditions().unwrap()[0].since, since);
    restarted.slots(&host).set_gauges(Some(reading(60)));
    dispatcher.read_guards();
    assert!(store.open_conditions().unwrap().is_empty());
}

/// Timed-out asks stay visible across their retry gap, without retaining
/// unrelated holders of an earlier host-floor outage.
#[test]
fn disk_condition_survives_retry_and_forgets_recovered_floor_holders() {
    use crate::gauges::{DiskGauge, Limit};
    use crate::service::gate::{HeldBack, Need};
    let (config, _dir) = config("disk-retry-condition");
    let host = config.service.host.clone();
    let clock = Arc::new(FakeClock::new(Timestamp(1_000_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let shared = Arc::new(Shared::new(2));
    let dispatcher =
        Dispatcher::new(config, clock.clone(), Arc::new(Failing), shared.clone()).unwrap();
    let shortage = ticket(&store, "shortage", &[]).id;
    let floor = ticket(&store, "floor only", &[]).id;
    for id in [shortage, floor] {
        store
            .append_event(id, "placed", &json!({"host": host}))
            .unwrap();
    }
    let slots = shared.slots(&host);
    slots.set_clock(clock.clone());
    let reading = |free_gb| Gauges {
        disks: vec![DiskGauge {
            path: "lanes".into(),
            free_gb,
            min_free_gb: 20,
            lanes: true,
            unreadable: false,
        }],
        ..Default::default()
    };
    slots.set_gauges(Some(reading(10)));
    slots.note_guarded(Limit::Disk, Some(floor));
    dispatcher.read_guards();
    let initial = store
        .open_conditions()
        .unwrap()
        .into_iter()
        .find(|c| c.name == format!("host:{host}:disk"))
        .unwrap();
    assert_eq!(initial.tickets, [floor]);
    slots.set_gauges(Some(reading(50)));
    let need = Need {
        ticket: Some(shortage),
        repo: "example/widgets".into(),
        disk_gb: 40,
        retry_secs: 60,
        ..Need::default()
    };
    assert!(matches!(
        slots.take("check", Duration::ZERO, &need),
        Err(HeldBack::Disk { .. })
    ));
    clock.advance(Duration::from_secs(60));
    dispatcher.read_guards();
    let open = store
        .open_conditions()
        .unwrap()
        .into_iter()
        .find(|c| c.name == format!("host:{host}:disk"))
        .unwrap();
    assert_eq!(
        open.since, initial.since,
        "retry must not restart the alert clock"
    );
    assert_eq!(
        open.tickets,
        [shortage],
        "the recovered floor's holder is not held by this repo"
    );
    assert!(matches!(
        slots.take("check", Duration::ZERO, &need),
        Err(HeldBack::Disk { .. })
    ));
    slots.set_gauges(Some(reading(60)));
    dispatcher.read_guards();
    assert!(
        store
            .open_conditions()
            .unwrap()
            .iter()
            .all(|c| c.name != format!("host:{host}:disk")),
        "room ends a retained wait"
    );
    slots.set_gauges(Some(reading(50)));
    dispatcher.read_guards();
    assert!(
        store
            .open_conditions()
            .unwrap()
            .iter()
            .all(|c| c.name != format!("host:{host}:disk")),
        "an old wait does not reopen without another ask"
    );
    assert!(matches!(
        slots.take("check", Duration::ZERO, &need),
        Err(HeldBack::Disk { .. })
    ));
    clock.advance(Duration::from_secs(91));
    dispatcher.read_guards();
    assert!(
        store
            .open_conditions()
            .unwrap()
            .iter()
            .all(|c| c.name != format!("host:{host}:disk")),
        "an abandoned retry must expire"
    );
    assert!(matches!(
        slots.take("check", Duration::ZERO, &need),
        Err(HeldBack::Disk { .. })
    ));
    slots.withdraw("check");
    dispatcher.read_guards();
    assert!(
        store
            .open_conditions()
            .unwrap()
            .iter()
            .all(|c| c.name != format!("host:{host}:disk")),
        "withdrawal ends the wait"
    );
}

/// Space reserved for another build is not an actual disk shortage.
#[test]
fn disk_promises_alone_open_no_disk_condition() {
    use crate::gauges::DiskGauge;
    use crate::service::gate::{HeldBack, Need};
    let (config, _dir) = config("repo-disk-promise");
    let host = config.service.host.clone();
    let clock = Arc::new(FakeClock::new(Timestamp(1_000_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let shared = Arc::new(Shared::new(2));
    let dispatcher = Dispatcher::new(config, clock, Arc::new(Failing), shared.clone()).unwrap();
    let slots = shared.slots(&host);
    slots.set_gauges(Some(Gauges {
        disks: vec![DiskGauge {
            path: "lanes".into(),
            free_gb: 100,
            min_free_gb: 20,
            lanes: true,
            unreadable: false,
        }],
        ..Default::default()
    }));
    let need = Need {
        repo: "example/widgets".into(),
        disk_gb: 57,
        ..Need::default()
    };
    assert!(slots.take("first", Duration::ZERO, &need).is_ok());
    let (tx, rx) = std::sync::mpsc::channel();
    let waiting = {
        let slots = slots.clone();
        std::thread::spawn(move || {
            slots.take_noting("second", Duration::from_secs(10), &need, &|why| {
                if matches!(why, HeldBack::Disk { .. }) {
                    tx.send(()).unwrap();
                }
            })
        })
    };
    rx.recv_timeout(Duration::from_secs(3)).unwrap();
    dispatcher.read_guards();
    assert!(
        store
            .open_conditions()
            .unwrap()
            .iter()
            .all(|c| c.name != format!("host:{host}:disk"))
    );
    slots.free_key("first");
    assert!(waiting.join().unwrap().is_ok());
}
