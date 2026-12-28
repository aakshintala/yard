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
        let mut template = briefs.read(name).unwrap();
        if name == "build.md" || name == "fix.md" {
            let rules = briefs.read("tests.md").unwrap();
            template = format!("{}\n\n{template}", rules.trim_end());
        }
        // A first review leads with the code-review method (t-1210).
        if name == "review.md" {
            let method = briefs.read(CODE_REVIEW_BRIEF).unwrap();
            template = format!("{}\n\n{template}", method.trim_end());
        }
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
    // The ending's rules are static too: they are in the shared prefix, and
    // only its facts and commands, which name the job's key, come after.
    let ending = briefs.read(ENDING_BRIEF).unwrap();
    let rules = &ending[..ending.find("## Ending this job").unwrap()];
    // This harness's session is given no environment, and the rules say so.
    let about = "This session does not get the job's environment, so `yard job end` and \
                 `yard slot run` cannot find the job or its token by itself. ";
    let rules = crate::briefs::fill(rules, &[("about", about)]);
    assert!(shared.contains(rules.trim_end()), "{shared}");
    assert!(shared.contains("yard slot run"), "{shared}");
    assert!(shared.contains("You are asked to send the whole form, with any question, findings and measurements in it. It goes only to yard, the service that gave you this job, for yard's roles to read."), "{shared}");
    for prompt in [&one, &two] {
        let tail = &prompt[shared.len()..];
        assert!(tail.contains("## Ticket t-"), "{prompt}");
        assert!(tail.contains("## Ending this job"), "{prompt}");
        assert!(tail.contains("this job's key:"), "{prompt}");
        assert!(tail.contains("## Building in a slot"), "{prompt}");
    }
}

/// A repair's rules and a merge's rules on its generated files are static
/// text too: two jobs for different tickets share them, and only the
/// failure and the list of files come after the ticket.
#[test]
fn a_repair_and_a_merge_with_generated_files_share_their_rules_across_tickets() {
    let setup = Setup::new("shared-prefix-sections");
    let mut config = setup.config();
    let builder = config.models[&(JobKind::Build, Tier::Normal)].clone();
    config.models.insert((JobKind::Fix, Tier::Normal), builder);
    let briefs = config.briefs.clone();
    let runner = LiveJobRunner::new(config);
    let rules = |name: &str, heading: &str| {
        let text = briefs.read(name).unwrap();
        text[..text.find(heading).unwrap()].trim_end().to_string()
    };
    let repair = JobSpec {
        repair: Some(CheckFailure {
            tests: vec!["widgets::holds_three".to_string()],
            log: "/nowhere".to_string(),
            running: None,
        }),
        ..setup.spec(JobKind::Build)
    };
    let merge = JobSpec {
        conflict: Some(MergeConflict {
            main: CommitSha("abc123".to_string()),
            files: vec!["src/widget.rs".to_string()],
            generated: vec![Regenerate {
                glob: "app/*.txt".to_string(),
                paths: vec!["app/a.txt".to_string()],
                command: "make a".to_string(),
            }],
        }),
        ..setup.spec(JobKind::Fix)
    };
    for (spec, text) in [
        (repair, rules(REPAIR_BRIEF, "## The local check failed")),
        (
            merge,
            rules(MERGE_GENERATED_BRIEF, "## The generated files"),
        ),
    ] {
        let mut other = other_ticket(&spec);
        if let Some(conflict) = &mut other.conflict {
            conflict.generated[0].paths = vec!["app/b.txt".to_string()];
        }
        if let Some(failure) = &mut other.repair {
            failure.tests = vec!["gadgets::leaks".to_string()];
        }
        let one = runner.prepare(&spec).unwrap().prompt.unwrap();
        let two = runner.prepare(&other).unwrap().prompt.unwrap();
        let shared = common_prefix(&one, &two);
        assert!(shared.contains(&text), "{shared}");
        assert!(!shared.contains("t-3") && !shared.contains("t-48"));
    }
}

/// An activation's fixed part goes to the system prompt, where Claude Code
/// caches it across sessions (t-1164): two activations on different
/// subjects get the same `system.md`, their prompts only the rest, and
/// both start with none of the startup material a role does not use. A
/// resume keeps the system prompt its session started with.
#[test]
fn an_activations_fixed_part_is_its_system_prompt_and_its_launch_is_stripped() {
    use crate::brief::{FIXED_CLOSE, FIXED_OPEN};
    use crate::ports::job_runner::builtin::SYSTEM_PROMPT;
    let setup = Setup::new("activation-system");
    let runner = setup.runner();
    setup.record("DONE", "Settled.");
    fs::write(
        setup.bin("claude.pre"),
        "printf '%s %s' \"$CLAUDE_CODE_DISABLE_CLAUDE_MDS\" \"$ENABLE_CLAUDEAI_MCP_SERVERS\" \
         > \"$dir/strip-$n\"\n",
    )
    .unwrap();
    let fixed = format!("{FIXED_OPEN}The preamble and the charter.\n{FIXED_CLOSE}");
    let activation = |subject: &str| JobSpec {
        models: None,
        kind: JobKind::Activation,
        brief: format!("{fixed}## Subject\n\n{subject}\n"),
        activation: Some(super::super::super::ActivationJob {
            warm_up: false,
            command_output_max_chars: None,
            outputs: None,
            id: 9,
            model: "example/role".to_string(),
            timeout_ms: 60_000,
            token: "role-token-for-9".to_string(),
            compact_window_tokens: 0,
            prompt_cache: None,
            role_tools: None,
            auto_mode_settings: None,
            owner_messages: Vec::new(),
        }),
        ..setup.spec(JobKind::Activation)
    };
    let mut jobs = Vec::new();
    for (n, subject) in [(1, "Ticket t-5 parked"), (2, "Topic T-8 asked")] {
        let key = format!("t-0-activation-{n}-9");
        let job = runner.start(&key, &activation(subject)).unwrap();
        runner.wait_for(&job, wait::bound()).unwrap();
        let system = setup.job_dir(&key).join(SYSTEM_PROMPT);
        assert_eq!(fs::read_to_string(&system).unwrap(), fixed);
        let argv = fs::read_to_string(setup.bin(&format!("claude-{n}.argv"))).unwrap();
        let file = format!("--append-system-prompt-file\n{}\n", system.display());
        assert!(argv.contains(&file), "{argv}");
        assert!(argv.contains("--disable-slash-commands\n"), "{argv}");
        assert!(argv.contains("--strict-mcp-config\n"), "{argv}");
        let strip = fs::read_to_string(setup.bin(&format!("strip-{n}"))).unwrap();
        assert_eq!(strip, "1 false");
        let prompt = delivered(&setup, n);
        assert!(prompt.contains(subject), "{prompt}");
        assert!(!prompt.contains("The preamble"), "{prompt}");
        jobs.push(job);
    }
    let next = runner
        .resume(
            "t-0-activation-3-9",
            &jobs[0],
            &activation("Ticket t-5 parked again"),
            "What changed.",
        )
        .unwrap();
    runner.wait_for(&next, wait::bound()).unwrap();
    let argv = fs::read_to_string(setup.bin("claude-3.argv")).unwrap();
    assert!(argv.contains("--resume\n"), "{argv}");
    assert!(!argv.contains("--append-system-prompt-file"), "{argv}");
    assert!(argv.contains("--disable-slash-commands\n"), "{argv}");
    assert!(
        !setup
            .job_dir("t-0-activation-3-9")
            .join(SYSTEM_PROMPT)
            .exists()
    );
}
