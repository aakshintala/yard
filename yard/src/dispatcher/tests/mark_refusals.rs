//! t-823: why a ticket may not be marked for each host in `[hosts]`, as a
//! diagnosis that names a host reads it (review-rounds.md, section 2c).

use super::*;

#[test]
fn a_host_that_serves_the_repo_takes_the_mark_and_others_say_why_not() {
    let (mut config, _dir, host) = two_hosts("mark-refusals");
    config.hosts.get_mut("fit-host").unwrap().worker_token = Some("token".into());
    let clock: Arc<dyn Clock> =
        Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let store = Store::open(&config.database, clock).unwrap();
    let row = ticket(&store, "a", &[]);

    // A worker not yet heard from counts: the ticket waits for it.
    let marks = mark_refusals(&config, None, &row);
    assert_eq!(marks.get(&host), Some(&None));
    assert_eq!(marks.get("fit-host"), Some(&None));
    assert_eq!(marks.len(), 2);
    assert_eq!(
        mark_refusal(&config, None, "mac", &row).as_deref(),
        Some("host mac is not in yardd's [hosts]")
    );

    let mut elsewhere = row.clone();
    elsewhere.repo = "other/repo".to_string();
    assert_eq!(
        mark_refusal(&config, None, &host, &elsewhere),
        Some(format!("{host} does not list other/repo"))
    );
}
