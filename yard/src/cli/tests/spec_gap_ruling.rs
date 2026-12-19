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
    let alert = &format!(
        "{}\n{}",
        alerts[0].body,
        alerts[0].detail.clone().unwrap_or_default()
    );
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

fn verify_keeping_open(causes: Vec<(FindingId, Cause)>) -> JobOutput {
    JobOutput::Verify {
        quotes: quoted(&[FindingId(1)]),
        reading: None,
        open: vec![FindingId(1)],
        blocks_main: Vec::new(),
        new: Vec::new(),
        surveyor: Vec::new(),
        preexisting: Vec::new(),
        causes,
        elsewhere: Vec::new(),
        titles: Default::default(),
        failed: Vec::new(),
    }
}

/// t-1059: a spec_gap is ruled, the fix runs, two verifies still keep the
/// finding open and the ticket parks `finding_stuck`. `yard unpark --ruling`
/// there must settle the finding as `yard settle` does (or be refused), not
/// release the park with the finding open.
#[test]
fn a_ruling_on_a_stuck_spec_gap_finding_settles_it_or_is_refused() {
    let world = World::new("stuck-gap-ruling");
    world.new_ticket("Work", &[]);
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![(
            "No doc settles how X; decide".to_string(),
            Cause::Implementation,
        )],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    world.jobs.script(
        JobKind::Verify,
        JobState::Succeeded,
        verify_keeping_open(vec![(FindingId(1), Cause::SpecGap)]),
    );
    let park = drive(&world);
    assert_eq!(park.value["report"]["reason"], "spec_gap", "{}", park.text);
    world
        .yard(&["unpark", "t-1", "--by", "surveyor", "--ruling", NOTE])
        .unwrap();
    for _ in 0..2 {
        world.jobs.script(
            JobKind::Verify,
            JobState::Succeeded,
            verify_keeping_open(Vec::new()),
        );
    }
    let park = drive(&world);
    assert_eq!(
        park.value["report"]["reason"], "finding_stuck",
        "{}",
        park.text
    );
    let ruled = world.yard(&["unpark", "t-1", "--by", "surveyor", "--ruling", NOTE]);
    // This build settles rather than refuses (t-1059).
    assert!(ruled.is_ok(), "{ruled:?}");
    assert!(
        world.store.open_findings(TicketId(1)).unwrap().is_empty(),
        "the ruling released the park and left the stuck spec_gap finding open"
    );
    let record = world.store.events(TicketId(1)).unwrap();
    let tail = &record[record.len() - 2..];
    assert_eq!(tail[0].name, "findings.settled");
    assert_eq!(tail[0].payload["findings"], json!([1]));
    assert_eq!(tail[0].payload["cause"], "disputed");
    assert_eq!(tail[0].payload["ruling"], NOTE);
    assert_eq!(tail[1].name, "unparked");
}
