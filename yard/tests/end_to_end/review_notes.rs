//! review-rounds.md, section 1j (t-554): a finding the reviewer gives the
//! severity `note` is posted on the PR, one summary comment per review pass,
//! and never goes to a fix round nor holds the merge; only blocking findings
//! do. The default pipeline reviews before its first push, so its reviews'
//! notes wait for `publish` to open the PR (ci-throughput.md, section 2).

use super::*;
use yard::store::FindingState;

/// The PR comments that list a review pass's notes.
fn note_comments(world: &World) -> Vec<(IssueNumber, String)> {
    let comments = world.code_host.comments();
    let notes = comments.into_iter();
    notes
        .filter(|(_, text)| text.starts_with("<!-- yard:review-notes "))
        .collect()
}

fn review(blocking: &[&str], notes: &[&str]) -> JobOutput {
    let cause = Cause::Implementation;
    let texts = |texts: &[&str]| texts.iter().map(|text| (text.to_string(), cause)).collect();
    JobOutput::Review {
        blocks_main: Vec::new(),
        findings: texts(blocking),
        notes: texts(notes),
    }
}

#[test]
fn only_the_blocking_finding_goes_to_the_fix_and_the_note_is_posted_on_the_pr() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let blocking = "src/widget.rs:42: drops the fourth item without an error.";
    let note = "src/widget.rs:57: `n` would read better as `count`.";
    let output = review(&[blocking], &[note]);
    let succeeded = JobState::Succeeded;
    world.jobs.script(JobKind::Review, succeeded, output);

    // The reviews, the fix and its verify run before the first push.
    assert_eq!(world.run(ticket), done());

    // The fix and the verify were sent the blocking finding alone.
    let started = world.jobs.started();
    for kind in [JobKind::Fix, JobKind::Verify] {
        let spec = started.iter().find(|spec| spec.kind == kind).unwrap();
        let sent: Vec<_> = spec
            .findings
            .iter()
            .map(|f| f.body.lines().next())
            .collect();
        assert_eq!(sent, [Some(blocking)], "{kind}");
    }
    // The note went on the PR in one comment, with its file and line, and
    // stays in the store with the ticket, never open.
    let comments = note_comments(&world);
    assert_eq!(comments.len(), 1, "{comments:?}");
    assert_eq!(comments[0].0, IssueNumber(1));
    assert!(comments[0].1.contains(&format!("- {note}")), "{comments:?}");
    assert!(!comments[0].1.contains(blocking), "{comments:?}");
    let findings = world.store.findings(ticket).unwrap();
    let noted: Vec<_> = findings
        .iter()
        .filter(|finding| finding.state == FindingState::Noted)
        .map(|finding| finding.body.as_str())
        .collect();
    assert_eq!(noted, [note]);
    assert!(world.record(ticket).contains(&"merge.done".to_string()));
}

#[test]
fn a_review_with_only_notes_merges_with_no_fix_and_a_repeated_note_is_posted_once() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let first = "src/widget.rs:57: `n` would read better as `count`.";
    let second = "src/widget.rs:80: this loop could be an iterator.";
    let succeeded = JobState::Succeeded;
    // The code review notes one thing; the behaviour review notes it again,
    // at the same file and line in the same words, and one more.
    world
        .jobs
        .script(JobKind::Review, succeeded, review(&[], &[first]));
    world
        .jobs
        .script(JobKind::Behaviour, succeeded, review(&[], &[first, second]));

    assert_eq!(world.run(ticket), done());

    let record = world.record(ticket);
    assert!(!record.contains(&"fix.done".to_string()), "{record:?}");
    assert!(record.contains(&"merge.done".to_string()), "{record:?}");
    let started = world.jobs.started();
    assert!(!started.iter().any(|spec| spec.kind == JobKind::Fix));
    // Each review.done approved: notes are no finding ids.
    let reviewed: Vec<_> = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .filter(|event| event.name == "review.done")
        .map(|event| event.payload["findings"].clone())
        .collect();
    assert_eq!(reviewed, [serde_json::json!([]), serde_json::json!([])]);
    // One comment per pass; the second lists only the note that is new.
    let comments = note_comments(&world);
    assert_eq!(comments.len(), 2, "{comments:?}");
    assert!(comments[0].1.contains(first));
    assert!(comments[1].1.contains(second));
    assert!(!comments[1].1.contains(first), "{comments:?}");
    assert_eq!(world.store.open_findings(ticket).unwrap(), Vec::new());
}

#[test]
fn a_pass_with_no_new_note_posts_nothing() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let note = "src/widget.rs:57: `n` would read better as `count`.";
    let succeeded = JobState::Succeeded;
    world
        .jobs
        .script(JobKind::Review, succeeded, review(&[], &[note]));
    world
        .jobs
        .script(JobKind::Behaviour, succeeded, review(&[], &[note]));

    assert_eq!(world.run(ticket), done());

    assert_eq!(note_comments(&world).len(), 1);
}

#[test]
fn notes_made_before_the_pr_opens_are_posted_on_it_once_at_publish() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let first = "src/widget.rs:57: `n` would read better as `count`.";
    let second = "src/widget.rs:80: this loop could be an iterator.";
    let succeeded = JobState::Succeeded;
    world
        .jobs
        .script(JobKind::Review, succeeded, review(&[], &[first]));
    world
        .jobs
        .script(JobKind::Behaviour, succeeded, review(&[], &[first, second]));
    // CI has not finished when the PR opens: the first pass ends waiting on
    // it, after both reviews and the publish.
    world.code_host.open_with(CheckState::Pending);

    let report = world.run(ticket);
    assert!(matches!(report.outcome, Outcome::Wait { .. }), "{report:?}");
    let record = world.record(ticket);
    let at = |name: &str| record.iter().position(|step| step == name).unwrap();
    assert!(at("review.done") < at("push.done"), "{record:?}");
    // Both reviews ran with no PR; their notes went on it when it opened.
    let comments = note_comments(&world);
    assert_eq!(comments.len(), 2, "{comments:?}");
    assert!(comments.iter().all(|(issue, _)| *issue == IssueNumber(1)));
    assert!(comments[0].1.contains(first), "{comments:?}");
    assert!(comments[1].1.contains(second), "{comments:?}");
    assert!(!comments[1].1.contains(first), "{comments:?}");

    // CI goes green; the pass that merges posts nothing more.
    let green = FakeCodeHost::snapshot(&sha("c1"), CheckState::Passed);
    world.code_host.set_pr(PrNumber(1), green).unwrap();
    assert_eq!(world.run(ticket), done());
    assert_eq!(note_comments(&world), comments);
}

#[test]
fn a_failed_post_of_earlier_notes_at_publish_is_retried_before_the_pr_counts_as_opened() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let note = "src/widget.rs:57: `n` would read better as `count`.";
    let succeeded = JobState::Succeeded;
    world
        .jobs
        .script(JobKind::Review, succeeded, review(&[], &[note]));
    world
        .jobs
        .script(JobKind::Behaviour, succeeded, review(&[], &[note]));
    world.code_host.open_with(CheckState::Pending);
    // The one post at publish fails.
    world.code_host.fail_next_upsert_comment();

    let first = world.conductor("lane-a").run(ticket);
    assert!(first.is_err(), "{first:?}");
    assert!(note_comments(&world).is_empty());
    assert!(!world.record(ticket).iter().any(|s| s == "pr.opened"));

    // The next pass posts it, once.
    let report = world.run(ticket);
    assert!(matches!(report.outcome, Outcome::Wait { .. }), "{report:?}");
    let comments = note_comments(&world);
    assert_eq!(comments.len(), 1, "{comments:?}");
    assert!(comments[0].1.contains(note), "{comments:?}");
}
