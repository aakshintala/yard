//! The status note through the engine (roles.md section 3, The status note;
//! t-1181): the tick queues it for a repo with pack activity, and its brief
//! is the status preamble, the charter and the facts pack.

use super::*;
use crate::store::OWNER;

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

/// Start the repo's note and return its activation id.
fn due_note(h: &mut Harness) -> i64 {
    h.config.status.every_hours = 4;
    let t1 = ticket(&h.store, "one", &[]).id;
    h.park(t1);
    let ids = h.tick();
    ids.into_iter()
        .find(|id| h.row(*id).subject.starts_with("status:"))
        .expect("a status activation")
}

/// A clean exit with no post is a settled end: a pack with nothing for
/// sections 1 and 2 yields no post and no retry (t-1181).
#[test]
fn a_status_note_that_ends_cleanly_with_no_post_settles_and_is_not_retried() {
    let mut h = harness("");
    h.jobs.hold(true);
    let id = due_note(&mut h);
    h.jobs.hold(false);
    h.tick();
    assert_eq!(h.row(id).end_reason, Some(EndReason::Settled));
    assert!(h.store.open_topics(OWNER).unwrap().is_empty());
    let more = h.tick();
    assert!(
        more.iter()
            .all(|other| !h.row(*other).subject.starts_with("status:")),
        "no retry: {more:?}"
    );
}

/// The post path ends settled the same way.
#[test]
fn a_status_note_that_posted_settles() {
    let mut h = harness("");
    h.jobs.hold(true);
    let id = due_note(&mut h);
    h.writing(Some(id));
    h.post(ROLE, OWNER, PostKind::Post, None);
    h.writing(None);
    h.jobs.hold(false);
    h.tick();
    assert_eq!(h.row(id).end_reason, Some(EndReason::Settled));
}

/// A repo whose role left a park behind, its note due at the next tick,
/// which starts the preparation run: its id and the ticket. The run is held.
fn preparing(h: &mut Harness) -> (i64, crate::types::TicketId) {
    let t1 = ticket(&h.store, "one", &[]).id;
    h.park(t1);
    for _ in 0..4 {
        h.tick();
    }
    h.jobs.hold(true);
    h.config.status.every_hours = 4;
    let [prep] = h.tick().try_into().unwrap();
    assert!(h.row(prep).subject.starts_with("status_prep:"));
    (prep, t1)
}

fn status_rows(h: &Harness) -> usize {
    let rows = h.rows();
    rows.iter()
        .filter(|row| row.subject.starts_with("status:"))
        .count()
}

/// t-1772: the run before the note has the role's ordinary brief, with the
/// park listed, and the note's pack is built after it ended.
#[test]
fn a_park_starts_the_preparation_run_and_the_note_follows_its_end() {
    let mut h = harness("");
    let (prep, t1) = preparing(&mut h);
    let started = h.jobs.started();
    let brief = &started
        .iter()
        .find(|spec| spec.activation.as_ref().map(|a| a.id) == Some(prep))
        .unwrap()
        .brief;
    for said in [
        &format!("- Park: {t1} one: `job_failed`"),
        "Before the status note of example/widgets",
        "Handle each item listed above",
        "Land tickets.",
    ] {
        assert!(brief.contains(said), "{said}\n{brief}");
    }
    assert!(!brief.contains("### Parked (taken by a role)"), "{brief}");
    assert!(h.tick().is_empty());
    assert_eq!(status_rows(&h), 0);
    h.store.append_event(t1, "unparked", &json!({})).unwrap();
    h.jobs.hold(false);
    let [note] = h.tick().try_into().unwrap();
    assert_eq!(h.row(prep).end_reason, Some(EndReason::Settled));
    assert!(h.row(note).subject.starts_with("status:"));
    let started = h.jobs.started();
    let pack = &started.last().unwrap().brief;
    assert!(
        pack.contains("### Parked (taken by a role)\n\nNone."),
        "{pack}"
    );
}

#[test]
fn a_failed_preparation_run_is_followed_by_the_note_and_alerts_nobody() {
    let mut h = harness("");
    h.jobs.hold(false);
    let t1 = ticket(&h.store, "one", &[]).id;
    h.park(t1);
    for _ in 0..4 {
        h.tick();
    }
    let alerts = h.alerts().len();
    h.config.status.every_hours = 4;
    h.jobs
        .script(JobKind::Activation, JobState::Failed, JobOutput::None);
    let [prep] = h.tick().try_into().unwrap();
    let [note] = h.tick().try_into().unwrap();
    assert_eq!(h.row(prep).end_reason, Some(EndReason::Failed));
    assert!(h.row(note).subject.starts_with("status:"));
    assert_eq!(h.alerts().len(), alerts);
    h.tick();
    assert_eq!(status_rows(&h), 1);
}

#[test]
fn the_tick_queues_the_note_of_a_preparation_run_that_ended_without_one() {
    let mut h = harness("");
    let (prep, _) = preparing(&mut h);
    crate::store::testing::execute(
        &h.store,
        "UPDATE activations SET state = 'ended', end_reason = 'settled' WHERE id = ?1",
        [prep],
    );
    assert_eq!(status_rows(&h), 0);
    let [note] = h.tick().try_into().unwrap();
    assert!(h.row(note).subject.starts_with("status:"));
    h.tick();
    assert_eq!(status_rows(&h), 1);
}
