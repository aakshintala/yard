//! A repo's lane share in `ticket ready` and `milestone list` through yardd
//! (order.md section 3), counted over the sets it holds in memory.

use super::*;
use crate::StoreConfig;
use crate::cli::Cli;
use crate::conductor::ConductorError;
use crate::config::Config;
use crate::ports::clock::fake::FakeClock;
use crate::store::ADMIN;
use crate::types::Timestamp;

const REPO: &str = "example/widgets";

/// Runs no pass: the tests only read.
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

/// The share `yard set` stored is read, not only the file's. A ticket with a
/// pass at work counts though nothing claims it; a claimed one whose harness
/// wait has ended, and is not running, does not.
#[test]
fn yardd_counts_the_running_and_not_the_resumed() {
    let dir = crate::testing::TempDir::new("share", "live-sets");
    let text = crate::config::testing::full("yard.db");
    let config = Config::parse(&text, dir.path()).unwrap();
    let clock: Arc<dyn Clock> = Arc::new(FakeClock::new(Timestamp(1_800_000_000_000)));
    let store = Store::open_configured(&config, clock.clone()).unwrap();
    let make = |title: &str, milestone: &str| {
        let id = crate::store::testing::ticket(&store, title, &[]).id;
        store.set_milestone(id, Some(milestone)).unwrap();
        id
    };
    for (key, value) in [("share_milestones", r#"["app"]"#), ("share_percent", "25")] {
        let name = format!("repos.{REPO}.{key}");
        crate::settings::set(&config, &store, &name, Some(value), ADMIN, "test").unwrap();
    }
    let running = make("running", "one");
    let resumed = make("resumed", "app");
    let fix = make("fix", "app");
    let holder = crate::service::holder(&config.service.host);
    store
        .claim(resumed, &holder, Duration::from_secs(3600))
        .unwrap();
    let server = Server {
        config: config.clone().into(),
        clock,
        lanes: Arc::new(NoLanes),
        shared: Arc::new(Shared::new(1)),
        request_timeout: Duration::from_secs(1),
        response_timeout: Duration::from_secs(1),
    };
    {
        let mut state = server.shared.lock();
        state.running.insert(running);
        state.harness_resumed.insert(resumed);
    }

    let answer = |args: [&str; 3]| {
        let request = Request {
            command: Cli::try_parse_from(args).unwrap().command,
            stdin: String::new(),
            token: None,
        };
        let Response::Ok(output) = server.answer(&request) else {
            panic!("{args:?} was refused");
        };
        output
    };
    let listed = answer(["yard", "milestone", "list"]);
    assert!(
        listed.text.contains("it holds 0 of the 1 lanes held"),
        "{}",
        listed.text
    );
    let ready = answer(["yard", "ticket", "ready"]);
    assert_eq!(
        ready.value[0]["id"],
        serde_json::json!(fix),
        "{}",
        ready.text
    );
}
