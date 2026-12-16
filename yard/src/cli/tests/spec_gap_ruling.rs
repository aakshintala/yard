//! One ruling is enough (t-616): `yard unpark --ruling` on a `spec_gap` park
//! decides the park's gaps, a surveyor hold on them included, so the fix
//! step fixes them and parks no `surveyor` asking for a second ruling.

use super::*;

/// A verify that keeps the review's finding open as a `spec_gap` and holds
/// it for surveyor parks `spec_gap`, with an alert naming the one command
/// that rules. That ruling releases the park, the fix runs with it, and no
/// `surveyor` park follows for the finding.
#[test]
fn a_spec_gap_ruling_decides_the_finding_and_no_surveyor_park_follows() {
    let world = World::new("spec-gap-one-ruling");
    world.new_ticket("Work", &[]);
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![(
            "UNDECIDED: which unit is the timeout in".to_string(),
            Cause::Implementation,
        )],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    let held = JobOutput::Verify {
        quotes: quoted(&[FindingId(1)]),
        reading: None,
        open: vec![FindingId(1)],
        blocks_main: Vec::new(),
        new: Vec::new(),
        surveyor: vec![FindingId(1)],
        preexisting: Vec::new(),
        causes: vec![(FindingId(1), Cause::SpecGap)],
        elsewhere: Vec::new(),
        titles: Default::default(),
        failed: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Verify, JobState::Succeeded, held);
    let park = drive(&world);
    assert_eq!(park.code, EXIT_PARK, "{}", park.text);
    assert_eq!(park.value["report"]["reason"], "spec_gap");
    let alerts: Vec<_> = world
        .store
        .posts_since(Timestamp(0))
        .unwrap()
        .into_iter()
        .filter(|post| post.kind == PostKind::Alert && post.sender == "yardd")
        .collect();
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    let alert = &alerts[0].body;
    assert!(
        alert.contains("`yard unpark t-1 --ruling <text>`") && alert.contains("no `yard settle`"),
        "{alert}"
    );

    world
        .yard(&["unpark", "t-1", "--by", "surveyor", "--ruling", NOTE])
        .unwrap();
    let closed = JobOutput::Verify {
        quotes: Vec::new(),
        reading: None,
        open: Vec::new(),
        blocks_main: Vec::new(),
        new: Vec::new(),
        surveyor: Vec::new(),
        preexisting: Vec::new(),
        causes: Vec::new(),
        elsewhere: Vec::new(),
        titles: Default::default(),
        failed: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Verify, JobState::Succeeded, closed);
    let done = drive(&world);
    assert_eq!(done.code, EXIT_DONE, "{}", done.text);
    let record = world.store.events(TicketId(1)).unwrap();
    let parks: Vec<_> = record
        .iter()
        .filter(|event| event.name == "parked")
        .map(|event| event.payload["reason"].clone())
        .collect();
    assert_eq!(parks, [json!("spec_gap")], "{parks:?}");
    let briefs: Vec<String> = world
        .jobs
        .started()
        .into_iter()
        .filter(|spec| spec.kind == JobKind::Fix)
        .map(|spec| spec.brief)
        .collect();
    assert_eq!(briefs.len(), 2, "one fix before the park, one after");
    assert!(
        briefs[1].contains(&format!("- D-1-1: {NOTE}")),
        "{}",
        briefs[1]
    );
}
