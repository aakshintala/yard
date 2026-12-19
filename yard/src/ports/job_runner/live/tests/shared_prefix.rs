//! Static text first (t-1079): two jobs of one kind for different tickets
//! get prompts that share a byte-identical prefix holding every static
//! instruction, so a harness can cache it across tickets. The ticket line,
//! ids and the job's own text come after it.

use super::every_job::delivered;
use super::*;

/// The same job for another ticket: other id, ticket text, findings, docs
/// and commit of main.
fn other_ticket(spec: &JobSpec) -> JobSpec {
    let mut other = spec.clone();
    other.ticket = TicketId(48);
    other.brief = "Remove the gadget\n\nNothing uses it.".to_string();
    other.docs = "## Repo docs\n\nRead these files of the repo before you start:\n\n- `x.md`\n\n"
        .to_string();
    for finding in &mut other.findings {
        finding.id = FindingId(91);
        finding.body = "The gadget leaks.".to_string();
    }
    if let Some(conflict) = &mut other.conflict {
        conflict.main = CommitSha("def456".to_string());
        conflict.files = vec!["src/gadget.rs".to_string()];
    }
    if other.merge_review.is_some() {
        other.merge_review = Some("This branch (t-48): Gadget".to_string());
    }
    other
}

fn common_prefix<'a>(a: &'a str, b: &str) -> &'a str {
    let n = a
        .char_indices()
        .zip(b.chars())
        .find(|((_, x), y)| x != y)
        .map_or(a.len().min(b.len()), |((at, _), _)| at);
    &a[..n]
}

/// Each ticket brief's static part, everything before `{{docs}}`, holds no
/// ticket placeholder, and two jobs of its kind for different tickets share
/// it, filled, as a byte-identical prefix that ends after "How to end".
#[test]
fn two_jobs_of_one_kind_for_different_tickets_share_every_static_instruction() {
    let setup = Setup::new("shared-prefix");
    let mut config = setup.config();
    let builder = config.models[&(JobKind::Build, Tier::Normal)].clone();
    let reviewer = config.models[&(JobKind::Review, Tier::Normal)].clone();
    config.models.insert((JobKind::Fix, Tier::Normal), builder);
    for kind in [JobKind::Behaviour, JobKind::Questions] {
        config.models.insert((kind, Tier::Normal), reviewer.clone());
    }
    let briefs = config.briefs.clone();
    let base = config.base_branch.clone();
    let runner = LiveJobRunner::new(config);
    let merge = JobSpec {
        conflict: Some(MergeConflict {
            main: CommitSha("abc123".to_string()),
            files: vec!["src/widget.rs".to_string()],
            generated: Vec::new(),
        }),
        ..setup.spec(JobKind::Fix)
    };
    let merge_review = JobSpec {
        merge_review: Some("This branch (t-3): Widget".to_string()),
        ..setup.spec(JobKind::Review)
    };
    let jobs = [
        ("build.md", setup.spec(JobKind::Build)),
        ("fix.md", setup.spec(JobKind::Fix)),
        ("verify.md", setup.spec(JobKind::Verify)),
        ("review.md", setup.spec(JobKind::Review)),
        ("review-behaviour.md", setup.spec(JobKind::Behaviour)),
        ("diagnose.md", setup.spec(JobKind::Diagnose)),
        // A task ticket's pass adds `questions-task.md` before its ending,
        // which the template does not hold; `briefs.rs` checks where.
        (
            "questions.md",
            JobSpec {
                ticket_kind: TicketKind::Bug,
                ..setup.spec(JobKind::Questions)
            },
        ),
        (MERGE_BRIEF, merge),
        (MERGE_REVIEW_BRIEF, merge_review),
    ];
    for (name, spec) in jobs {
        let template = briefs.read(name).unwrap();
        let at = template
            .find("{{docs}}")
            .unwrap_or_else(|| panic!("{name}"));
        let head = &template[..at];
        assert!(
            head.contains("## How to end"),
            "{name}: its ending is not static"
        );
        for variable in [
            "{{ticket}}",
            "{{brief}}",
            "{{findings}}",
            "{{main}}",
            "{{files}}",
        ] {
            assert!(
                !head.contains(variable),
                "{name}: {variable} before {{{{docs}}}}"
            );
        }
        let head = fill(head, &spec, &base, "");
        let other = other_ticket(&spec);
        let one = runner.prepare(&spec).unwrap().prompt.unwrap();
        let two = runner.prepare(&other).unwrap().prompt.unwrap();
        let shared = common_prefix(&one, &two);
        assert!(shared.starts_with(&head), "{name}: shared only\n{shared}");
        assert!(
            !shared.contains("t-3") && !shared.contains("t-48"),
            "{name}"
        );
        // The ticket line is in the tail, after the static text.
        assert!(one[head.len()..].contains("## Ticket t-3"), "{name}");
        assert!(two[head.len()..].contains("## Ticket t-48"), "{name}");
    }
}

/// What the harness is sent for two build jobs: the every-job section, then
/// the brief's static text, the same bytes for both tickets; the ticket and
/// the ending's job key come after.
#[test]
fn the_harness_gets_the_every_job_section_and_static_text_as_one_shared_prefix() {
    let setup = Setup::new("shared-prefix-sent");
    let mut config = setup.harnessed(&[]);
    for harness in config.harness.table.values_mut() {
        harness.carries_env = false;
    }
    let briefs = config.briefs.clone();
    let runner = LiveJobRunner::new(config);
    setup.record("DONE", "Done.");
    let build = JobSpec {
        token: Some(crate::ports::job_runner::LaneToken(
            "yard_lane_x".to_string(),
        )),
        ..setup.spec(JobKind::Build)
    };
    let other = other_ticket(&build);
    for (key, spec) in [("t-3-build-1-1", &build), ("t-48-build-1-1", &other)] {
        let job = runner.start(key, spec).unwrap();
        runner.wait_for(&job, wait::bound()).unwrap();
    }
    let (one, two) = (delivered(&setup, 1), delivered(&setup, 2));
    let every = briefs.read(EVERY_JOB_BRIEF).unwrap();
    let template = briefs.read("build.md").unwrap();
    let head = &template[..template.find("{{docs}}").unwrap()];
    let shared = common_prefix(&one, &two);
    assert!(shared.starts_with(every.trim_end()), "{shared}");
    assert!(shared.contains(head), "{shared}");
    assert!(shared.contains("Never load its CPU on purpose"), "{shared}");
    for prompt in [&one, &two] {
        let tail = &prompt[shared.len()..];
        assert!(tail.contains("## Ticket t-"), "{prompt}");
        assert!(tail.contains("this job's key:"), "{prompt}");
    }
}
