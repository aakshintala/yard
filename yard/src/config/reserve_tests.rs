//! `[hosts.<name>] reserve` (repos.md section 5, "Lanes held for a repo").

use std::path::Path;

use super::{Config, testing};

/// The example with `reserve` set on its one host, of 2 lanes.
fn with_reserve(reserve: &str) -> String {
    let text = testing::full("yard.db");
    let set = text.replacen(
        "[hosts.lane-host]\n",
        &format!("[hosts.lane-host]\nreserve = {reserve}\n"),
        1,
    );
    assert_ne!(set, text);
    set
}

/// No hold by default; a hold of a configured repo up to the host's lanes
/// loads.
#[test]
fn a_reserve_loads_and_defaults_to_none() {
    let config = Config::parse(&testing::full("yard.db"), Path::new("")).unwrap();
    assert!(config.hosts["lane-host"].reserve.is_empty());
    let config =
        Config::parse(&with_reserve("{ \"example/widgets\" = 2 }"), Path::new("")).unwrap();
    assert_eq!(config.hosts["lane-host"].reserve["example/widgets"], 2);
}

/// Holds past the host's lanes, or for a repo the config does not name,
/// refuse the load.
#[test]
fn a_reserve_past_the_hosts_lanes_or_of_an_unknown_repo_is_refused_at_load() {
    let err = Config::parse(&with_reserve("{ \"example/widgets\" = 3 }"), Path::new(""))
        .unwrap_err()
        .to_string();
    assert!(err.contains("more than the host's 2 lanes"), "{err}");
    let err = Config::parse(&with_reserve("{ \"example/other\" = 1 }"), Path::new(""))
        .unwrap_err()
        .to_string();
    assert!(err.contains("not a configured repo"), "{err}");
}
