//! `[hosts.<name>] max_cpu_pressure` and `build_threads` (repos.md,
//! Amendment 2026-12-12).

use std::path::Path;

use super::{Config, Host, testing};

/// `max_cpu_pressure` and `build_threads` load from `[hosts.<name>]`,
/// none by default, and the CPU ceiling reaches the host's guards
/// (repos.md, Amendment 2026-12-12).
#[test]
fn a_hosts_cpu_ceiling_and_build_threads_load_with_none_by_default() {
    let text = testing::text("yard.db");
    let config = Config::parse(&text, Path::new("")).unwrap();
    let host = &config.hosts["lane-host"];
    assert_eq!((host.max_cpu_pressure, host.build_threads), (None, None));
    assert_eq!(host.guards().max_cpu_pressure, None);
    assert_eq!(Host::build_threads_of(&config, "unlisted"), None);
    let set = text.replacen(
        "[hosts.lane-host]\n",
        "[hosts.lane-host]\nmax_cpu_pressure = 40\nbuild_threads = 6\n",
        1,
    );
    assert_ne!(set, text);
    let config = Config::parse(&set, Path::new("")).unwrap();
    assert_eq!(
        config.hosts["lane-host"].guards().max_cpu_pressure,
        Some(40)
    );
    assert_eq!(Host::build_threads_of(&config, "lane-host"), Some(6));
}
