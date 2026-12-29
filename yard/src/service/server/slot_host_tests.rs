//! Where a `yard job run --slot` helper is placed ([`Server::slot_host`],
//! harness.md section 1, "With a build slot", t-1224): the host named, or the
//! freest connected one that has build slots, serves the repo and takes
//! unmarked work.

use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;

use super::*;
use crate::conductor::ConductorError;
use crate::config::Config;
use crate::ports::clock::fake::FakeClock;
use crate::ports::job_runner::remote::Connection;
use crate::types::Timestamp;
use crate::worker::protocol::Message;

struct NoLanes;

impl Lanes for NoLanes {
    fn pass(&self, _: TicketId, _: &Shared) -> Result<crate::conductor::Report, ConductorError> {
        unreachable!("no pass")
    }
    fn main_ci(&self, _: &str) -> Result<crate::ports::github::BaseCi, ConductorError> {
        unreachable!("no main")
    }
    fn adopt(
        &self,
        _: TicketId,
        _: &str,
        _: &str,
        _: bool,
    ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
        unreachable!("no adoption")
    }
}

/// Worker hosts `names`, each a copy of the test config's host with builds,
/// and the test config's own host made one with no builds.
pub(super) fn config(dir: &crate::testing::TempDir, names: &[&str], builds: u32) -> Config {
    let mut config = Config::parse(&crate::config::testing::full("yard.db"), dir.path()).unwrap();
    let template = config.hosts.values().next().unwrap().clone();
    config.hosts.clear();
    for name in names {
        let mut host = template.clone();
        host.builds = builds;
        host.worker_token = Some(PathBuf::from("token"));
        config.hosts.insert((*name).to_string(), host);
    }
    config
}

/// A server whose workers are `connected`: each `(host, repos, only_marked)`.
pub(super) fn server(
    config: Config,
    connected: &[(&str, &[&str], bool)],
) -> (Server, Vec<TcpStream>) {
    let shared = Arc::new(Shared::new(1));
    let mut peers = Vec::new();
    for (host, repos, only_marked) in connected {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        peers.push(listener.accept().unwrap().0);
        let connection = Arc::new(Connection::new(host, stream));
        connection.receive(Message::Capacity {
            lanes: Some(1),
            builds: Some(1),
            jobs: None,
            repos: repos.iter().map(|r| (*r).to_string()).collect(),
            only_marked: *only_marked,
            refuse_harness: Vec::new(),
            check_env: Vec::new(),
            test_threads: None,
            os: None,
            split: false,
        });
        assert!(shared.workers.insert(connection));
    }
    let server = Server {
        config: config.into(),
        clock: Arc::new(FakeClock::new(Timestamp(1_800_000_000_000))),
        lanes: Arc::new(NoLanes),
        shared,
        request_timeout: Duration::from_secs(1),
        response_timeout: Duration::from_secs(1),
    };
    (server, peers)
}

fn pick(server: &Server, repo: Option<&str>) -> Result<(String, String), String> {
    server
        .slot_host(&server.config.get(), repo, None)
        .map_err(|error| error.to_string())
}

#[test]
fn a_slot_helper_goes_to_the_connected_unmarked_host_that_serves_the_repo() {
    let dir = crate::testing::TempDir::new("slot-host", "pick");
    let config = config(&dir, &["down", "marked", "other", "good"], 2);
    let repo = config.repos.keys().next().unwrap().clone();
    let (server, _peers) = server(
        config,
        &[
            ("marked", &[&repo], true),
            ("other", &["example/else"], false),
            ("good", &[&repo], false),
        ],
    );
    // `down` has no worker, `marked` takes only marked work, `other` serves
    // another repo: only `good` is eligible, with or without `--repo`.
    assert_eq!(
        pick(&server, Some(&repo)),
        Ok((repo.clone(), "good".to_string()))
    );
    assert_eq!(pick(&server, None), Ok((repo.clone(), "good".to_string())));
    assert!(
        pick(&server, Some("example/unknown"))
            .unwrap_err()
            .contains("not a repo")
    );
}

#[test]
fn a_slot_helper_refuses_a_worker_reporting_zero_build_capacity() {
    let dir = crate::testing::TempDir::new("slot-host", "zero-capacity");
    let config = config(&dir, &["a"], 2);
    let repo = config.repos.keys().next().unwrap().clone();
    let (server, _peers) = server(config, &[("a", &[&repo], false)]);
    server
        .shared
        .workers
        .get("a")
        .unwrap()
        .receive(Message::Capacity {
            lanes: Some(1),
            builds: Some(0),
            jobs: None,
            repos: vec![repo],
            only_marked: false,
            refuse_harness: Vec::new(),
            check_env: Vec::new(),
            test_threads: None,
            os: None,
            split: false,
        });
    assert!(pick(&server, None).unwrap_err().contains("nowhere to run"));
}

#[test]
fn a_slot_helper_is_refused_when_no_host_is_eligible() {
    let dir = crate::testing::TempDir::new("slot-host", "refuse");
    // Connected, serving and unmarked, but with no build slots.
    let config = config(&dir, &["a"], 0);
    let repo = config.repos.keys().next().unwrap().clone();
    let (server, _peers) = server(config, &[("a", &[&repo], false)]);
    assert!(pick(&server, None).unwrap_err().contains("nowhere to run"));
    // Build slots, but marked-only, or not connected.
    let config = self::config(&dir, &["a", "b"], 2);
    let (server, _peers) = self::server(config, &[("a", &[&repo], true)]);
    assert!(pick(&server, None).unwrap_err().contains("nowhere to run"));
}

#[test]
fn a_named_host_is_taken_over_the_first_by_name_and_so_is_a_marked_one() {
    let dir = crate::testing::TempDir::new("slot-host", "named");
    let config = config(&dir, &["a", "b", "marked"], 2);
    let repo = config.repos.keys().next().unwrap().clone();
    let (server, _peers) = server(
        config,
        &[
            ("a", &[&repo], false),
            ("b", &[&repo], false),
            ("marked", &[&repo], true),
        ],
    );
    for name in ["b", "marked"] {
        assert_eq!(
            server
                .slot_host(&server.config.get(), None, Some(name))
                .unwrap(),
            (repo.clone(), name.to_string())
        );
    }
}

#[test]
fn a_named_host_that_cannot_run_the_helper_is_refused_with_its_reason() {
    let dir = crate::testing::TempDir::new("slot-host", "named-refusals");
    let mut config = config(&dir, &["away", "else", "good", "none"], 2);
    config.hosts.get_mut("none").unwrap().builds = 0;
    let repo = config.repos.keys().next().unwrap().clone();
    let (server, _peers) = server(
        config,
        &[
            ("else", &["example/else"], false),
            ("good", &[&repo], false),
            ("none", &[&repo], false),
        ],
    );
    for (name, why) in [
        ("unknown", "is not in the config".to_string()),
        ("away", "is not connected".to_string()),
        ("else", format!("does not serve {repo}")),
        ("none", "has no build slots".to_string()),
    ] {
        let error = server
            .slot_host(&server.config.get(), None, Some(name))
            .unwrap_err()
            .to_string();
        assert!(error.contains(&format!("host {name} {why}")), "{error}");
    }
}

#[test]
fn without_a_named_host_the_freest_is_picked_and_a_tie_goes_by_name() {
    let dir = crate::testing::TempDir::new("slot-host", "freest");
    let config = config(&dir, &["a", "b"], 2);
    let repo = config.repos.keys().next().unwrap().clone();
    let (server, _peers) = server(config, &[("a", &[&repo], false), ("b", &[&repo], false)]);
    // Each worker reports one build slot.
    let picked = || pick(&server, None).unwrap().1;
    assert_eq!(picked(), "a");
    let take = |host: &str| server.shared.slots(host).reserve("t-1-build", None);
    take("a");
    assert_eq!(picked(), "b");
    // None free and as many builds on each: it still starts, by name.
    take("b");
    assert_eq!(picked(), "a");
    // None free: the fewest builds waiting or running wins over the name.
    server.shared.slots("a").reserve("t-2-build", None);
    assert_eq!(picked(), "b");
}
