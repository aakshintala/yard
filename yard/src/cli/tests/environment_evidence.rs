//! A verify's cause `environment` and the command that backs it, through
//! the conductor and the store (t-819, D-819-1): a cause without evidence
//! is dropped in the store and the event alike, so the fold, the briefs and
//! the next verify read the same cause.

use super::*;

/// The command and last error line a verify gives for its cause
/// `environment`.
const FAILED: &str = "`cargo test widget`: signal: 9, SIGKILL: kill";

fn verify(causes: Vec<(FindingId, Cause)>, failed: Vec<(FindingId, String)>) -> JobOutput {
    verify_with(Vec::new(), causes, failed)
}

/// [`verify`] with the quote an open finding that is no environment one
/// needs.
fn verify_quoting(causes: Vec<(FindingId, Cause)>, failed: Vec<(FindingId, String)>) -> JobOutput {
    verify_with(quoted(&[FindingId(1)]), causes, failed)
}

fn verify_with(
    quotes: Vec<(FindingId, crate::ports::job_runner::Quote)>,
    causes: Vec<(FindingId, Cause)>,
    failed: Vec<(FindingId, String)>,
) -> JobOutput {
    JobOutput::Verify {
        quotes,
        reading: None,
        open: vec![FindingId(1)],
        blocks_main: Vec::new(),
        new: Vec::new(),
        surveyor: Vec::new(),
        preexisting: Vec::new(),
        causes,
        elsewhere: Vec::new(),
        titles: Default::default(),
        failed,
    }
}

fn started(world: &World, kind: JobKind) -> usize {
    world
        .jobs
        .started()
        .into_iter()
        .filter(|spec| spec.kind == kind)
        .count()
}

/// An `environment` cause from before the evidence was asked for, and a
/// verify that leaves the cause out as one that stands: no verify gave it
/// a command, so the finding takes `implementation` in the store and the
/// event, and goes to a fix, not another park. A later verify that gives
/// it `environment` with a command is a change from what the store holds,
/// so it records and parks (t-819, D-819-1).
#[test]
fn an_old_environment_cause_with_no_command_goes_to_a_fix_and_a_later_command_parks() {
    let world = World::new("environment-old-record");
    world.new_ticket("Work", &[]);
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![("the widget test fails".to_string(), Cause::Implementation)],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    world.jobs.script(
        JobKind::Verify,
        JobState::Succeeded,
        verify(
            vec![(FindingId(1), Cause::Environment)],
            vec![(FindingId(1), FAILED.to_string())],
        ),
    );
    let park = drive(&world);
    assert_eq!(park.code, EXIT_PARK, "{}", park.text);
    // The record as a yardd from before the evidence wrote it: the cause
    // stands in the store and the event, and no command with it.
    let database = rusqlite::Connection::open(&world.config.database).unwrap();
    database
        .execute_batch("DROP TRIGGER events_no_update")
        .unwrap();
    database
        .execute(
            "UPDATE events SET payload = json_remove(payload, '$.failed', '$.refused') \
             WHERE name = 'verify.done'",
            [],
        )
        .unwrap();
    drop(database);
    // A changed history is not what the kept state was folded from.
    world.store.rebuild_states(None).unwrap();
    world
        .yard(&["unpark", "t-1", "--by", "surveyor", "--why", "go on"])
        .unwrap();
    // The verify after the unpark keeps the finding open and leaves its
    // cause out, as the brief directs when the cause stands.
    world.jobs.script(
        JobKind::Verify,
        JobState::Succeeded,
        verify_quoting(Vec::new(), Vec::new()),
    );
    world.jobs.script(
        JobKind::Verify,
        JobState::Succeeded,
        verify(
            vec![(FindingId(1), Cause::Environment)],
            vec![(FindingId(1), FAILED.to_string())],
        ),
    );
    let again = drive(&world);
    assert_eq!(again.code, EXIT_PARK, "{}", again.text);
    assert_eq!(again.value["report"]["reason"], "environment");
    assert!(
        again.value["report"]["seen"]
            .as_str()
            .unwrap()
            .contains(FAILED),
        "{}",
        again.text
    );
    // The fix before the first verify, and one between the unpark's verify
    // and the last one.
    assert_eq!(
        (
            started(&world, JobKind::Fix),
            started(&world, JobKind::Verify)
        ),
        (2, 3)
    );
    let record = world.store.events(TicketId(1)).unwrap();
    let parks = record.iter().filter(|event| event.name == "parked").count();
    assert_eq!(parks, 2, "{record:?}");
    let verified: Vec<_> = record
        .iter()
        .filter(|event| event.name == "verify.done")
        .collect();
    assert_eq!(verified[1].payload["refused"], json!([1]));
    assert_eq!(
        verified[1].payload["causes"],
        json!({"1": "implementation"})
    );
    assert_eq!(verified[2].payload["causes"], json!({"1": "environment"}));
    let finding = &world.store.findings(TicketId(1)).unwrap()[0];
    assert_eq!(finding.cause, Cause::Environment);
}

/// A finding with a command from an earlier verify, and a verify after the
/// unpark that gives `environment` with an empty entry: the cause is
/// refused with its entry, the finding takes `implementation` in the store
/// and the event, and the ticket goes to a fix job, not a second park. The
/// command an earlier verify gave does not keep the refused cause standing
/// (t-819, D-819-1).
#[test]
fn a_malformed_replacement_verify_goes_to_a_fix_though_an_earlier_one_gave_a_command() {
    let world = World::new("environment-malformed-replacement");
    world.new_ticket("Work", &[]);
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![("the widget test fails".to_string(), Cause::Implementation)],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    world.jobs.script(
        JobKind::Verify,
        JobState::Succeeded,
        verify(
            vec![(FindingId(1), Cause::Environment)],
            vec![(FindingId(1), FAILED.to_string())],
        ),
    );
    let park = drive(&world);
    assert_eq!(park.code, EXIT_PARK, "{}", park.text);
    world
        .yard(&["unpark", "t-1", "--by", "surveyor", "--why", "go on"])
        .unwrap();
    world.jobs.script(
        JobKind::Verify,
        JobState::Succeeded,
        verify(
            vec![(FindingId(1), Cause::Environment)],
            vec![(FindingId(1), String::new())],
        ),
    );
    // The refused verify ends in a fix job, and a later verify that gives
    // `environment` with a command parks again.
    world.jobs.script(
        JobKind::Verify,
        JobState::Succeeded,
        verify(
            vec![(FindingId(1), Cause::Environment)],
            vec![(FindingId(1), FAILED.to_string())],
        ),
    );
    let again = drive(&world);
    assert_eq!(again.code, EXIT_PARK, "{}", again.text);
    assert_eq!(again.value["report"]["reason"], "environment");
    assert!(
        again.value["report"]["seen"]
            .as_str()
            .unwrap()
            .contains(FAILED),
        "{}",
        again.text
    );
    assert_eq!(
        (
            started(&world, JobKind::Fix),
            started(&world, JobKind::Verify)
        ),
        (2, 3)
    );
    let record = world.store.events(TicketId(1)).unwrap();
    let verified: Vec<_> = record
        .iter()
        .filter(|event| event.name == "verify.done")
        .collect();
    assert_eq!(verified[1].payload["refused"], json!([1]));
    assert_eq!(
        verified[1].payload["causes"],
        json!({"1": "implementation"})
    );
    assert!(verified[1].payload.get("failed").is_none(), "{verified:?}");
}

/// A command that holds backticks, so the evidence's own delimiter appears
/// inside it, is still evidence: the cause parks (t-819).
#[test]
fn a_failed_command_holding_backticks_is_still_evidence() {
    let world = World::new("environment-backticks");
    world.new_ticket("Work", &[]);
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![("the widget test fails".to_string(), Cause::Implementation)],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    let text = "``:; echo cargo` test`: signal: 9, SIGKILL: kill";
    world.jobs.script(
        JobKind::Verify,
        JobState::Succeeded,
        verify(
            vec![(FindingId(1), Cause::Environment)],
            vec![(FindingId(1), text.to_string())],
        ),
    );
    let park = drive(&world);
    assert_eq!(park.code, EXIT_PARK, "{}", park.text);
    assert_eq!(park.value["report"]["reason"], "environment");
    let finding = &world.store.findings(TicketId(1)).unwrap()[0];
    assert_eq!(finding.cause, Cause::Environment);
}
