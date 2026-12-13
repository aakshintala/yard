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
