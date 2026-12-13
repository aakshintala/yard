//! A verify of a red main's fix may mark a new finding `blocks_main`, as a
//! review may (t-683): it then gets a fix round instead of being deferred.

use super::*;

/// t-683: a verify of a red main's fix is told main is red, and a new
/// finding it marks `blocks_main` gets a fix round of its own instead of
/// being deferred.
#[test]
fn a_verifys_new_finding_that_leaves_main_red_gets_a_fix_round() {
    let world = red_main_fix(
        "red-main-verify-blocks",
        &[
            ("src/a.rs:3: an unrelated name", Cause::Implementation),
            ("src/b.rs:9: main's test still fails", Cause::Implementation),
        ],
        &[1],
    );
    let verify = JobOutput::Verify {
        quotes: Vec::new(),
        reading: None,
        open: Vec::new(),
        new: vec!["src/b.rs:10: main's test still fails another way".to_string()],
        blocks_main: vec![0],
        surveyor: Vec::new(),
        preexisting: Vec::new(),
        causes: Vec::new(),
        elsewhere: Vec::new(),
        titles: Default::default(),
    };
    world
        .jobs
        .script(JobKind::Verify, JobState::Succeeded, verify);
    let done = drive(&world);
    assert_eq!(done.code, EXIT_DONE, "{}", done.text);
    let started = world.jobs.started();
    let verifies: Vec<&JobSpec> = started
        .iter()
        .filter(|spec| spec.kind == JobKind::Verify)
        .collect();
    assert!(
        verifies[0].brief.contains("## Main is red"),
        "{}",
        verifies[0].brief
    );
    assert!(
        verifies[0].brief.contains("blocks_main"),
        "{}",
        verifies[0].brief
    );
    let fixes: Vec<&JobSpec> = started
        .iter()
        .filter(|spec| spec.kind == JobKind::Fix)
        .collect();
    assert_eq!(fixes.len(), 2);
    let sent: Vec<FindingId> = fixes[1].findings.iter().map(|f| f.id).collect();
    assert_eq!(sent, [FindingId(3)]);
    let findings = world.store.findings(TicketId(1)).unwrap();
    let states: Vec<_> = findings.iter().map(|f| (f.id.0, f.state)).collect();
    use crate::store::FindingState::{Closed, Deferred};
    assert_eq!(states, [(1, Deferred), (2, Closed), (3, Closed)]);
    assert!(findings[2].blocks_main);
    assert_eq!(findings[2].follow_up, None);
}
