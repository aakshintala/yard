//! t-823, F-4023: the host refusals a diagnosis reads are those of the
//! workers connected when it is applied, not when the config was read.

use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;

use super::*;
use crate::config::Live;
use crate::ports::clock::Clock;
use crate::ports::clock::fake::FakeClock;
use crate::ports::job_runner::remote::Connection;
use crate::store::Store;
use crate::types::Timestamp;
use crate::worker::protocol::Message;

#[test]
fn a_worker_that_connects_mid_pass_changes_the_refusals_under_one_config() {
    let dir = crate::testing::TempDir::new("pass-settings", "marks");
    let mut config = Config::parse(&crate::config::testing::text("yard.db"), dir.path()).unwrap();
    let host = config.hosts.keys().next().unwrap().clone();
    config.hosts.get_mut(&host).unwrap().worker_token = Some(PathBuf::from("token"));
    let clock: Arc<dyn Clock> = Arc::new(FakeClock::new(Timestamp(1_000)));
    let store = Store::open(&config.database, clock).unwrap();
    let row = crate::store::testing::ticket(&store, "a", &[]);
    let shared = Shared::new(1);
    let live = Live::from(config.clone());
    let settings = Settings {
        config: &config,
        live: Some(&live),
        shared: &shared,
        repo: &row.repo,
        host: "elsewhere",
        held_by: "yardd",
        row: &row,
        cache: Default::default(),
    };

    // Not connected yet: the ticket may wait for it.
    assert_eq!(settings.read().host_marks.get(&host), Some(&None));

    // It connects and lists no repo: the same config now refuses it.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let _peer = listener.accept().unwrap();
    let connection = Arc::new(Connection::new(&host, stream));
    connection.receive(Message::Capacity {
        lanes: Some(1),
        builds: Some(1),
        jobs: None,
        repos: Vec::new(),
        only_marked: false,
        refuse_harness: Vec::new(),
        check_env: Vec::new(),
        test_threads: None,
        os: None,
    });
    assert!(shared.workers.insert(connection));

    let refusal = settings.read().host_marks.get(&host).cloned().unwrap();
    assert_eq!(refusal, Some(format!("{host} does not list {}", row.repo)));
}
