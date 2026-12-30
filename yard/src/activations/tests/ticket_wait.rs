//! A park kept parked behind another ticket (roles.md section 3, "How an
//! activation ends"; D-1174-1): `yard activation end --waiting-on <ticket>
//! --why <line>` ends the park activation `waiting`, and that ticket's
//! merge or close wakes the role on the park again.

use super::*;

/// A park on a new ticket, its running activation, and a second open
/// ticket the park waits on: the t-1137 case, kept parked until t-1171
/// is live.
fn parked_behind(h: &mut Harness) -> (TicketId, i64, i64, TicketId) {
    let parked = ticket(&h.store, "t-1137", &[]).id;
    let fix = ticket(&h.store, "t-1171", &[]).id;
    h.jobs.hold(true);
    let seq = h.park(parked);
    let [id] = h.tick().try_into().unwrap();
    (parked, seq, id, fix)
}

/// The ticket's case: the role keeps the park parked until the fix ticket
/// lands and says so. The park stays parked, the activation ends
/// `waiting` with no retry and no "failed twice" alert, and nothing more
/// starts on the park until the fix merges, which wakes the role on it.
#[test]
fn a_park_kept_parked_behind_a_ticket_ends_waiting_and_wakes_on_its_merge() {
    let mut h = harness("");
    let (parked, seq, id, fix) = parked_behind(&mut h);
    h.writing(Some(id));
    let wait = h
        .store
        .wait_on_ticket(fix, " kept parked until t-1171 is live ")
        .unwrap();
    assert_eq!(wait.why, "kept parked until t-1171 is live");
    h.writing(None);
    h.jobs.hold(false);
    assert!(h.tick().is_empty());
    let row = h.row(id);
    assert_eq!(row.end_reason, Some(EndReason::Waiting));
    assert_eq!(
        row.wait,
        Some(Box::new(crate::store::TicketWait {
            ticket: fix,
            why: "kept parked until t-1171 is live".to_string()
        }))
    );
    let line = crate::cli::activation_line(&row);
    assert!(
        line.contains(&format!(
            "waiting on {fix}: kept parked until t-1171 is live"
        )),
        "{line}"
    );
    // The park stays parked: no unpark, no close.
    assert!(h.store.park_still_parked(parked, seq).unwrap());
    // Nothing restarts it, and nothing alerts.
    assert!(h.tick().is_empty());
    assert_eq!(h.rows().len(), 1);
    assert!(h.alerts().iter().all(|alert| !alert.contains("twice")));
    // Another ticket's merge wakes nothing.
    let other = ticket(&h.store, "other", &[]).id;
    h.store
        .append_event(other, "merge.done", &json!({}))
        .unwrap();
    assert_eq!(h.rows().len(), 1);
    // The fix's merge wakes the role on the same park; its close after
    // the merge wakes nothing more.
    h.store.append_event(fix, "merge.done", &json!({})).unwrap();
    let rows = h.rows();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1].subject, format!("park:{seq}"));
    assert_eq!(rows[1].ticket, Some(parked));
    h.tick();
    h.store.close_ticket(fix).unwrap();
    assert_eq!(h.rows().len(), 2);
}

/// A fix ticket closed unmerged wakes the role on the park too.
#[test]
fn a_park_kept_parked_behind_a_ticket_wakes_when_it_closes_unmerged() {
    let mut h = harness("");
    let (_, seq, id, fix) = parked_behind(&mut h);
    h.writing(Some(id));
    h.store.wait_on_ticket(fix, "waits on the fix").unwrap();
    h.writing(None);
    h.jobs.hold(false);
    h.tick();
    assert_eq!(h.row(id).end_reason, Some(EndReason::Waiting));
    h.store.close_ticket(fix).unwrap();
    let rows = h.rows();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1].subject, format!("park:{seq}"));
}

/// An unrelated post in the park's thread starts a newer activation that
/// records no wait; the recorded wait still wakes the role when the fix
/// merges.
#[test]
fn a_newer_running_activation_on_the_park_without_a_wait_keeps_the_wait() {
    let mut h = harness("");
    let (_, seq, id, fix) = parked_behind(&mut h);
    h.writing(Some(id));
    h.store.wait_on_ticket(fix, "waits on the fix").unwrap();
    h.writing(None);
    h.jobs.hold(false);
    h.tick();
    assert_eq!(h.row(id).end_reason, Some(EndReason::Waiting));
    // A newer activation on the same park, with no wait of its own.
    let subject = Subject::of(SubjectKind::Park, Some(seq));
    let newer = h
        .store
        .start_activation("flywheel", subject, "owner")
        .unwrap();
    h.tick();
    assert_eq!(h.row(newer.id).wait, None);
    // The newer activation is still running: the merge marks it to go
    // again on the park rather than cancelling the promised wake.
    assert!(!h.row(newer.id).again);
    h.store.append_event(fix, "merge.done", &json!({})).unwrap();
    assert!(h.row(newer.id).again);
    assert_eq!(h.rows().len(), 2);
}

/// The park unparked before the fix lands: the merge wakes nothing.
#[test]
fn a_wait_on_a_park_that_was_unparked_wakes_nothing() {
    let mut h = harness("");
    let (parked, _, id, fix) = parked_behind(&mut h);
    h.writing(Some(id));
    h.store.wait_on_ticket(fix, "waits on the fix").unwrap();
    h.writing(None);
    h.jobs.hold(false);
    h.tick();
    h.store
        .append_event(parked, "unparked", &json!({}))
        .unwrap();
    h.store.append_event(fix, "merge.done", &json!({})).unwrap();
    assert_eq!(h.rows().len(), 1);
}

/// D-1174-1, 2: a wait on a ticket already merged or closed is refused,
/// saying to act on the park now; so are a blank or long reason, the
/// parked ticket itself, and a caller with no park activation.
#[test]
fn a_wait_on_a_merged_or_closed_ticket_is_refused() {
    let mut h = harness("");
    let (parked, _, id, fix) = parked_behind(&mut h);
    let refused = h.store.wait_on_ticket(fix, "x").unwrap_err().to_string();
    assert!(refused.contains("activation's token"), "{refused}");
    h.writing(Some(id));
    let merged = ticket(&h.store, "merged", &[]).id;
    h.store
        .append_event(merged, "merge.done", &json!({}))
        .unwrap();
    let closed = ticket(&h.store, "closed", &[]).id;
    h.store.close_ticket(closed).unwrap();
    for done in [merged, closed] {
        let refused = h.store.wait_on_ticket(done, "x").unwrap_err().to_string();
        assert!(refused.contains("already merged or closed"), "{refused}");
        assert!(refused.contains("act on"), "{refused}");
    }
    let refused = h.store.wait_on_ticket(parked, "x").unwrap_err().to_string();
    assert!(refused.contains("parked ticket itself"), "{refused}");
    for why in ["", " ", "two\nlines", &"x".repeat(201)] {
        let refused = h.store.wait_on_ticket(fix, why).unwrap_err().to_string();
        assert!(refused.contains("--why is one line"), "{refused}");
    }
    assert_eq!(h.row(id).wait, None);
    h.writing(None);
    h.jobs.hold(false);
    h.tick();
    // With no wait recorded the kept park still ends `unsettled`.
    assert_eq!(h.row(id).end_reason, Some(EndReason::Unsettled));
}

/// A wait on a ticket is for a park: an activation on a post is refused.
#[test]
fn a_wait_on_a_ticket_outside_a_park_is_refused() {
    let mut h = harness("");
    let fix = ticket(&h.store, "fix", &[]).id;
    h.jobs.hold(true);
    h.post("owner", ROLE, PostKind::Post, None);
    let [id] = h.tick().try_into().unwrap();
    h.writing(Some(id));
    let refused = h.store.wait_on_ticket(fix, "x").unwrap_err().to_string();
    assert!(refused.contains("ends a park activation"), "{refused}");
    h.writing(None);
}
