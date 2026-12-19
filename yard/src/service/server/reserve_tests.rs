//! Lanes held for a repo in `yard status` and `yard caps --reserve`
//! (repos.md section 5, "Lanes held for a repo").

use super::*;
use crate::cli::CapsArgs;
use crate::conductor::ConductorError;
use crate::config::Config;
use crate::ports::clock::fake::FakeClock;
use crate::types::Timestamp;

const HOST: &str = "lane-host";
const REPO: &str = "example/widgets";

/// Runs no pass: the tests only read and set caps.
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

/// The test config in a dir of its own, `lane-host` (2 lanes) holding
/// `hold` lanes for the repo when given.
fn config(name: &str, hold: Option<u32>) -> (Config, crate::testing::TempDir) {
    let dir = crate::testing::TempDir::new("reserve", name);
    let mut text = crate::config::testing::text("yard.db");
    if let Some(hold) = hold {
        let at = "[hosts.lane-host]\n";
        assert!(text.contains(at));
        text = text.replace(at, &format!("{at}reserve = {{ \"{REPO}\" = {hold} }}\n"));
    }
    let config = Config::parse(&text, dir.path()).unwrap();
    assert_eq!(config.hosts[HOST].lanes, 2);
    (config, dir)
}

fn server(config: &Config) -> Server {
    Server {
        config: config.clone().into(),
        clock: Arc::new(FakeClock::new(Timestamp(1_800_000_000_000))),
        lanes: Arc::new(NoLanes),
        shared: Arc::new(Shared::new(1)),
        request_timeout: Duration::from_secs(1),
        response_timeout: Duration::from_secs(1),
    }
}

fn caps(server: &Server, lanes: Option<u32>, reserve: Option<&str>) -> Result<Output, CliError> {
    server.caps_command(&Command::Caps(CapsArgs {
        host: HOST.to_string(),
        lanes,
        builds: None,
        jobs: None,
        reserve: reserve.map(str::to_string),
    }))
}

/// Each host row lists its holds with the lanes held and the lanes the
/// repo's tickets use there, in the JSON and the text; a host with no hold
/// shows none.
#[test]
fn status_shows_each_hold_with_its_used_and_held_lanes() {
    let (config, _dir) = config("status", Some(1));
    let clock: Arc<dyn Clock> = Arc::new(FakeClock::new(Timestamp(1_800_000_000_000)));
    let store = Store::open_configured(&config, clock.clone()).unwrap();
    let shared = Shared::new(1);
    let row = |value: &serde_json::Value, host: &str| {
        value["hosts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|h| h["name"] == host)
            .unwrap()["reserve"]
            .clone()
    };
    let (value, text) = status(&config, &clock, &shared).unwrap();
    assert_eq!(
        row(&value, HOST),
        json!([{"repo": REPO, "held": 1, "used": 0}])
    );
    assert!(
        text.contains("; reserve: example/widgets uses 0 of 1 held"),
        "{text}"
    );
    let service = config.service.host.clone();
    if service != HOST {
        assert_eq!(row(&value, &service), json!([]));
    }

    // A ticket of the repo claimed on the host takes a lane there.
    let id = crate::store::testing::ticket(&store, "a", &[]).id;
    store
        .claim(id, &crate::service::holder(HOST), Duration::from_secs(3600))
        .unwrap();
    let (value, text) = status(&config, &clock, &shared).unwrap();
    assert_eq!(
        row(&value, HOST),
        json!([{"repo": REPO, "held": 1, "used": 1}])
    );
    assert!(
        text.contains("; reserve: example/widgets uses 1 of 1 held"),
        "{text}"
    );
}

/// `yard caps --reserve` changes a hold live, refuses holds past the
/// host's lanes (and lanes lowered below the holds), and 0 drops the hold.
#[test]
fn caps_reserve_sets_a_hold_live_within_the_hosts_lanes() {
    let (config, _dir) = config("caps", None);
    let server = server(&config);
    let set = caps(&server, None, Some("example/widgets=2")).unwrap();
    assert_eq!(set.value["reserve"], json!({REPO: 2}), "{}", set.value);
    assert!(
        set.text.contains("; reserve example/widgets 2"),
        "{}",
        set.text
    );
    let store = Store::open_configured(&config, server.clock.clone()).unwrap();
    assert_eq!(
        crate::dispatcher::reserves(&store, &config, HOST).unwrap(),
        std::collections::BTreeMap::from([(REPO.to_string(), 2)])
    );

    let past = caps(&server, None, Some("example/widgets=3")).unwrap_err();
    assert!(
        past.to_string()
            .contains("would hold 3 lanes for repos, more than its 2 lanes"),
        "{past}"
    );
    let lowered = caps(&server, Some(1), None).unwrap_err();
    assert!(
        lowered.to_string().contains("more than its 1 lanes"),
        "{lowered}"
    );
    let unknown = caps(&server, None, Some("example/nowhere=1")).unwrap_err();
    assert!(unknown.to_string().contains("example/nowhere"), "{unknown}");
    assert!(caps(&server, None, Some("widgets")).is_err());

    let dropped = caps(&server, None, Some("example/widgets=0")).unwrap();
    assert_eq!(dropped.value["reserve"], json!({}));
    assert!(!dropped.text.contains("reserve"), "{}", dropped.text);
}
