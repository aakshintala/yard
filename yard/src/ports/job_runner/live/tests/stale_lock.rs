//! t-888: a stop reads a dead supervisor.

use super::*;

/// t-888: a first stop finds a job whose supervisor died with no `exit` (its
/// lock kept) gone, so it ends lost; a live supervisor, or one that wrote
/// `exit`, is not.
#[test]
fn a_stale_lock_with_no_exit_reads_as_a_gone_supervisor() {
    let setup = Setup::new("supervisor-gone");
    setup.record("DONE", "Done.");
    fs::write(setup.bin("hold"), "").unwrap();
    let key = "t-3-build-1-1";
    let runner = setup.runner();
    runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    wait_for_file(&setup.bin("run-started"));
    assert!(!runner.supervisor_gone(key), "a live supervisor");
    kill_supervisor(&setup, key);
    let until = Instant::now() + Duration::from_secs(10);
    while !runner.supervisor_gone(key) {
        assert!(Instant::now() < until, "never read as gone");
        thread::sleep(Duration::from_millis(50));
    }
    fs::write(setup.root.join(format!("state/{key}/exit")), "done").unwrap();
    assert!(!runner.supervisor_gone(key), "an exit was written");
    assert!(!runner.supervisor_gone("t-9-build-1-1"), "no such job");
}
