//! A finding a verify mis-tagged `environment` (t-757): `yard finding
//! cause` corrects it in one command, and once no open finding is left
//! with that cause the park lifts and the fix runs without parking again.

use super::*;

/// The diagnosis's command parses: before t-757 clap refused it with
/// "unrecognized subcommand 'finding'".
#[test]
fn the_finding_cause_command_parses() {
    let parsed = Cli::try_parse_from(["yard", "finding", "cause", "1", "implementation"]);
    let command = parsed.unwrap().command;
    let Command::Finding {
        command: FindingCommand::Cause { ids_then_cause, .. },
    } = command
    else {
        panic!("not a finding command: {command:?}");
    };
    assert_eq!(ids_then_cause, ["1", "implementation"]);
}

/// Without a decision or a ruling's text the command says what it needs
/// and writes nothing.
#[test]
fn a_correction_needs_a_decision_or_a_text() {
    let world = World::new("finding-cause-bare");
    world.new_ticket("Work", &[]);
    reviewed(&world, TicketId(1), &["the widget test fails".to_string()]);
    let before = world.store.events(TicketId(1)).unwrap().len();
    let error = world
        .yard(&["finding", "cause", "1", "implementation"])
        .unwrap_err();
    assert!(error.to_string().contains("--decision"), "{error}");
    assert_eq!(world.store.events(TicketId(1)).unwrap().len(), before);
}

/// Two findings a verify tagged `environment` park the ticket. One
/// command gives both the cause `implementation` under a ruling: the park
/// lifts, the fix runs with the findings, and no second park follows.
#[test]
fn a_mis_tagged_environment_finding_is_corrected_and_the_fix_runs() {
    let world = World::new("finding-cause");
    world.new_ticket("Work", &[]);
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![
            (
                "src/a.rs:3 the widget test fails".to_string(),
                Cause::Implementation,
            ),
            (
                "src/b.rs:9 the empty case panics".to_string(),
                Cause::Implementation,
            ),
        ],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    let open = vec![FindingId(1), FindingId(2)];
    let tagged = JobOutput::Verify {
        quotes: quoted(&open),
        reading: None,
        open: open.clone(),
        blocks_main: Vec::new(),
        new: Vec::new(),
        surveyor: Vec::new(),
        preexisting: Vec::new(),
        causes: vec![
            (FindingId(1), Cause::Environment),
            (FindingId(2), Cause::Environment),
        ],
        failed: vec![
            (
                FindingId(1),
                "`cargo test`: no space left on device".to_string(),
            ),
            (
                FindingId(2),
                "`cargo test`: no space left on device".to_string(),
            ),
        ],
        elsewhere: Vec::new(),
        titles: Default::default(),
    };
    world
        .jobs
        .script(JobKind::Verify, JobState::Succeeded, tagged);
    let park = drive(&world);
    assert_eq!(park.code, EXIT_PARK, "{}", park.text);
    assert_eq!(park.value["report"]["reason"], "environment");

    let corrected = world
        .yard(&[
            "finding",
            "cause",
            "1",
            "2",
            "implementation",
            "--by",
            "coordinator",
            "--text",
            NOTE,
        ])
        .unwrap();
    assert!(
        corrected.text.contains("D-1-1") && corrected.text.contains("may run again"),
        "{}",
        corrected.text
    );
    let record = world.store.events(TicketId(1)).unwrap();
    let names: Vec<&str> = record
        .iter()
        .rev()
        .take(2)
        .map(|event| event.name.as_str())
        .collect();
    assert_eq!(names, ["unparked", "findings.cause_set"]);

    let closed = JobOutput::Verify {
        quotes: Vec::new(),
        reading: None,
        open: Vec::new(),
        blocks_main: Vec::new(),
        new: Vec::new(),
        surveyor: Vec::new(),
        preexisting: Vec::new(),
        causes: Vec::new(),
        failed: Vec::new(),
        elsewhere: Vec::new(),
        titles: Default::default(),
    };
    world
        .jobs
        .script(JobKind::Verify, JobState::Succeeded, closed);
    let done = drive(&world);
    assert_eq!(done.code, EXIT_DONE, "{}", done.text);
    let record = world.store.events(TicketId(1)).unwrap();
    let parks = record.iter().filter(|event| event.name == "parked").count();
    assert_eq!(parks, 1, "the correction parks nothing again");
    let fixes: Vec<Vec<FindingId>> = world
        .jobs
        .started()
        .into_iter()
        .filter(|spec| spec.kind == JobKind::Fix)
        .map(|spec| spec.findings.iter().map(|finding| finding.id).collect())
        .collect();
    assert_eq!(fixes.len(), 2, "one fix before the park, one after");
    assert_eq!(fixes[1], open, "the fix after the correction is sent both");
}
