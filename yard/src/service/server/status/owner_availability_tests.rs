//! The read-only status report carries the same owner line as a role prompt.

use super::*;
use crate::ports::clock::fake::FakeClock;
use crate::types::Timestamp;

#[test]
fn status_reports_the_stored_availability_in_pacific() {
    let dir = crate::testing::TempDir::new("status", "owner-availability");
    let config = Config::parse(&crate::config::testing::full("yard.db"), dir.path()).unwrap();
    let clock: Arc<dyn Clock> = Arc::new(FakeClock::new(Timestamp(1_000)));
    let store = Store::open_configured(&config, clock.clone()).unwrap();
    store.set_owner_availability(false).unwrap();
    let (json, text) = status(&config, &clock, &Shared::new(1)).unwrap();
    let line = "Owner: away since 1969-12-31 16:00 PST. Away is not approval; anything needing the owner's yes still waits.";
    assert_eq!(json["owner_availability"], line);
    assert!(text.lines().any(|found| found == line));
    assert!(!store.owner_availability().unwrap().available);
}
