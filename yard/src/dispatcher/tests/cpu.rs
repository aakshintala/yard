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
