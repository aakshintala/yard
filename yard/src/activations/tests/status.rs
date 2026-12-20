//! The status note through the engine (roles.md section 3, The status note;
//! t-1181): the tick queues it for a repo with pack activity, and its brief
//! is the status preamble, the charter and the facts pack.

use super::*;

#[test]
fn a_park_makes_the_repos_note_due_and_its_brief_is_the_preamble_then_the_pack() {
    let mut h = harness("");
    h.config.status.every_hours = 4;
    // No activity yet: nothing is due.
    assert_eq!(h.tick(), Vec::<i64>::new());
    let t1 = ticket(&h.store, "one", &[]).id;
    h.park(t1);
    h.tick();
    let rows = h.rows();
    let status = rows
        .iter()
        .find(|row| row.subject.starts_with("status:"))
        .expect("a status activation");
    assert_eq!(status.role, ROLE);
    let spec = h
        .jobs
        .started()
        .into_iter()
        .find(|spec| spec.activation.as_ref().map(|a| a.id) == Some(status.id))
        .expect("the status activation started");
    for said in [
        "writing its status note",
        "# Flywheel\n\nLand tickets.",
        "Repo example/widgets, as of",
        "### Parked (taken by a role)",
        &format!("- {t1} one:"),
        "--work widgets-status",
    ] {
        assert!(spec.brief.contains(said), "{said}\n{}", spec.brief);
    }
    // The note is not due again within its period, park or not.
    let t2 = ticket(&h.store, "two", &[]).id;
    h.park(t2);
    h.clock.advance(Duration::from_secs(60 * 60));
    h.tick();
    let notes = h
        .rows()
        .iter()
        .filter(|row| row.subject.starts_with("status:"))
        .count();
    assert_eq!(notes, 1);
}
