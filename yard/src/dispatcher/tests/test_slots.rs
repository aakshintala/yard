//! A host's test slots are read with its other caps (ci-throughput.md,
//! section 5; D-874-1): a worker host splits its checks as one in `yardd` does.

use super::*;
use crate::ports::clock::fake::FakeClock;

/// A host with `test_slots` set gets its test pool and `NEXTEST_TEST_THREADS`
/// from `apply_caps`, a worker's host as well as the one `yardd` runs; a host
/// with the default 0 splits nothing.
#[test]
fn a_worker_host_gets_its_test_slots_as_a_host_in_yardd_does() {
    let (mut config, _dir) = config("test-slots-caps");
    let host = config.hosts.keys().next().unwrap().clone();
    let settings = config.hosts.get_mut(&host).unwrap();
    settings.worker_token = Some(PathBuf::from("token"));
    settings.test_slots = 2;
    settings.test_slot_threads = Some(4);
    assert!(config.remote(&host));
    let clock = Arc::new(FakeClock::new(Timestamp(1_000_000)));
    let store = Store::open(&config.database, clock).unwrap();
    let shared = Shared::new(1);

    apply_caps(&store, &config, &shared, &host).unwrap();
    assert_eq!(shared.slots(&host).test_cap(), 2);
    assert_eq!(shared.slots(&host).test_threads(), Some(4));

    config.hosts.get_mut(&host).unwrap().test_slots = 0;
    apply_caps(&store, &config, &shared, &host).unwrap();
    assert_eq!(shared.slots(&host).test_cap(), 0);
}
