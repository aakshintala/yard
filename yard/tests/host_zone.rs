//! With no `[console] time_zone`, times are in the host's zone, not the one of
//! the `TZ` `yardd` or a command was started with. The zone is the process's,
//! so the test runs in a process of its own.

use crate::own_process;
use yard::store::cards::set_process_zone;
use yard::store::shown_at;
use yard::types::Timestamp;

#[test]
fn no_configured_zone_ignores_the_tz_the_process_was_started_with() {
    if !own_process::is_child(
        module_path!(),
        "no_configured_zone_ignores_the_tz_the_process_was_started_with",
        &[("TZ", "Pacific/Kiritimati")],
    ) {
        return;
    }
    set_process_zone(None).unwrap();
    // hermetic: the variable this test started its process with.
    assert_eq!(std::env::var_os("TZ"), None);
    // 2026-12-24T21:13Z; no host of yard's is at UTC+14.
    let shown = shown_at(Timestamp(1_798_146_780_000));
    assert!(!shown.ends_with(" +14"), "{shown}");
}
