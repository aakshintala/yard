//! The briefs: every kind has one, how they end, what they hold, and the
//! ones a repo may own.

use super::*;

#[test]
fn repair_brief_does_not_advertise_an_unavailable_full_log() {
    let setup = Setup::new("repair-unavailable-log");
    let runner = LiveJobRunner::new(setup.config());
    let missing = setup.config().state.join("missing-check-log");
    assert!(!missing.exists());
    let spec = JobSpec {
        repair: Some(CheckFailure {
            tests: vec!["example::fails".to_string()],
            running: None,
            log: missing.to_string_lossy().into_owned(),
        }),
        ..setup.spec(JobKind::Build)
    };
    let prompt = runner.prepare(&spec).unwrap().prompt.unwrap();
    assert!(
        !prompt.contains("yard query --schema"),
        "ticket jobs must not be advised to query the store: {prompt}"
    );
    assert!(
        !prompt.contains(missing.to_str().unwrap()),
        "repair brief advertises a full log that cannot be read: {prompt}"
    );
}

#[test]
fn each_model_job_kind_has_a_brief_and_the_examples_in_them_parse() {
    let briefs = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
    for kind in [
        JobKind::Diagnose,
        JobKind::Build,
        JobKind::Questions,
        JobKind::Review,
        JobKind::Behaviour,
        JobKind::Fix,
        JobKind::Verify,
    ] {
        let brief = fs::read_to_string(briefs.join(format!("{kind}.md"))).unwrap();
        assert!(brief.contains("{{brief}}"), "{kind}");
        assert!(brief.contains("Do not delegate further."), "{kind}");
        // A reviewer's example is its `yard job end` form, which the form's
        // own checks take.
        if crate::store::node_of(kind).is_some_and(|node| matches!(node, "review" | "verify")) {
            let example = brief.split("```json\n").nth(1).unwrap();
            let example = example.split("\n```").next().unwrap();
            let form: serde_json::Value = serde_json::from_str(example).unwrap();
            let sent = [FindingId(12), FindingId(14)];
            let node = crate::store::node_of(kind).unwrap();
            let faults = crate::store::reviewer_forms::faults(node, "findings", &form, &sent);
            assert!(faults.is_empty(), "{kind}: {faults:?}");
            assert!(!brief.contains("STATUS:"), "{kind}");
        }
    }
}

/// `docs/design/pipeline.md`, P3: every author brief ends through `yard job
/// end` with its three outcomes, asks for no `STATUS:` line, and each JSON
/// example in it passes its node's form for `done`.
#[test]
fn every_author_brief_ends_through_the_tool_and_its_examples_pass_its_form() {
    let briefs = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
    for (name, node) in [
        ("build", "build"),
        ("fix", "fix"),
        ("diagnose", "diagnose"),
        ("questions", "questions"),
        ("merge", "merge"),
    ] {
        let brief = fs::read_to_string(briefs.join(format!("{name}.md"))).unwrap();
        // The questions pass only answers: its form goes on stdin, so it
        // writes no file.
        let end = match name {
            "questions" => "`yard job end <outcome> --form - <<'EOF'`",
            _ => "`yard job end <outcome> --form <file>`",
        };
        assert!(brief.contains(end), "{name}");
        for outcome in ["`done`", "`question`", "`blocked`", "`checked`"] {
            assert!(brief.contains(outcome), "{name}: {outcome}");
        }
        for kind in ["`environment`", "`denied`", "`other`"] {
            assert!(brief.contains(kind), "{name}: {kind}");
        }
        assert!(!brief.contains("STATUS:"), "{name}");
        assert!(!brief.contains("EVIDENCE"), "{name}");
        let examples: Vec<&str> = brief
            .split("```json\n")
            .skip(1)
            .map(|rest| &rest[..rest.find("```").unwrap()])
            .collect();
        // One per verdict in the diagnosis brief.
        assert!(examples.len() <= 3, "{name}");
        for example in examples {
            let checked = crate::store::validate(node, "done", example.trim());
            assert!(checked.is_ok(), "{name}: {example}: {checked:?}");
        }
    }
    for (name, brief) in [
        (
            REPAIR_BRIEF,
            fs::read_to_string(briefs.join(REPAIR_BRIEF)).unwrap(),
        ),
        (
            TASK_QUESTIONS_BRIEF,
            fs::read_to_string(briefs.join(TASK_QUESTIONS_BRIEF)).unwrap(),
        ),
    ] {
        assert!(!brief.contains("STATUS:"), "{name}");
        assert!(!brief.contains("DESCRIPTION:"), "{name}");
    }
}

/// The first sentence of `text` that names `yard job end` and the word
/// "once". A soft-wrapped Markdown line is part of its sentence; a blank
/// line, a list item, a heading or a code fence starts a new one.
fn sentence_with_once_about_job_end(text: &str) -> Option<String> {
    let mut blocks = vec![String::new()];
    for line in text.lines() {
        let trimmed = line.trim_start();
        let starts_block = trimmed.is_empty()
            || trimmed.starts_with(['#', '-', '*', '>'])
            || trimmed.starts_with("```")
            || trimmed
                .split_once(". ")
                .is_some_and(|(n, _)| n.parse::<u32>().is_ok());
        if starts_block {
            blocks.push(String::new());
        }
        let block = blocks.last_mut().unwrap();
        if !block.is_empty() {
            block.push(' ');
        }
        block.push_str(trimmed);
    }
    blocks
        .iter()
        .flat_map(|block| block.split(". "))
        .find(|sentence| {
            sentence.contains("`yard job end")
                && sentence
                    .split(|c: char| !c.is_alphanumeric())
                    .any(|word| word.eq_ignore_ascii_case("once"))
        })
        .map(str::to_string)
}

/// t-507: no brief says "once" about `yard job end`. yard already refuses a
/// second end after `recorded`, and the word led a harness's command
/// reviewer to refuse the agent's first, or a corrected, closing call.
#[test]
fn no_brief_says_once_about_yard_job_end() {
    let briefs = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
    for entry in fs::read_dir(&briefs).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            continue;
        }
        let brief = fs::read_to_string(&path).unwrap();
        assert_eq!(
            sentence_with_once_about_job_end(&brief),
            None,
            "{}",
            path.display()
        );
    }
}

/// The check catches "once" on the same line as `yard job end`, and on the
/// next line of the same sentence, and leaves a separate sentence, list item
/// or paragraph alone.
#[test]
fn the_once_check_follows_sentences_across_soft_line_breaks() {
    let same_line =
        "End by running `yard job end <outcome> --form <file>` once, where it holds JSON.";
    let wrapped =
        "End by running `yard job end <outcome> --form <file>`\nonce, where the file holds JSON.";
    let wrapped_earlier = "End with\n`yard job end`. Then, once\nthe file is ready, stop.";
    for text in [same_line, wrapped] {
        assert!(sentence_with_once_about_job_end(text).is_some(), "{text}");
    }
    let other_sentence = "End with `yard job end`. Run the tests once.";
    let other_paragraph = "End with `yard job end`.\n\nRun the tests once.";
    let other_item = "- End with `yard job end`\n- Run the tests once";
    for text in [wrapped_earlier, other_sentence, other_paragraph, other_item] {
        assert_eq!(sentence_with_once_about_job_end(text), None, "{text}");
    }
}

/// Every brief that carries the ticket names the repo docs: `{{docs}}` is
/// filled with the section the conductor built, and left empty when there
/// is none.
#[test]
fn every_brief_with_the_ticket_fills_the_docs_section() {
    let briefs = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
    for entry in fs::read_dir(&briefs).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            continue;
        }
        let brief = fs::read_to_string(&path).unwrap();
        if brief.contains("{{brief}}") {
            assert!(brief.contains("{{docs}}"), "{}", path.display());
        }
    }

    let setup = Setup::new("docs");
    let runner = LiveJobRunner::new(setup.config());
    let docs = "## Repo docs\n\nRead these files of the repo before you start:\n\n- `AGENTS.md`\n";
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        docs: docs.to_string(),
        ..setup.spec(JobKind::Build)
    };
    let prompt = runner.prepare(&spec).unwrap().prompt.unwrap();
    assert!(
        prompt.contains(&format!("{docs}\n## Ticket t-3\n")),
        "{prompt}"
    );
    let prompt = runner
        .prepare(&setup.spec(JobKind::Build))
        .unwrap()
        .prompt
        .unwrap();
    assert!(
        !prompt.contains("{{") && !prompt.contains("Repo docs"),
        "{prompt}"
    );
}

/// Both review briefs read the diff against the repo's own base branch.
#[test]
fn a_review_for_a_repo_on_develop_names_origin_develop() {
    let setup = Setup::new("base-branch");
    let mut config = LiveConfig {
        base_branch: "develop".to_string(),
        ..setup.config()
    };
    let reviewer = config.models[&(JobKind::Review, Tier::Normal)].clone();
    config
        .models
        .insert((JobKind::Behaviour, Tier::Normal), reviewer);
    let runner = LiveJobRunner::new(config);
    for kind in [JobKind::Review, JobKind::Behaviour] {
        let prompt = runner.prepare(&setup.spec(kind)).unwrap().prompt.unwrap();
        assert!(
            prompt.contains("`git diff origin/develop...HEAD`"),
            "{kind}: {prompt}"
        );
        assert!(!prompt.contains("{{"), "{kind}: {prompt}");
    }
}

/// A review of a branch behind main (t-506): the diff its brief names is
/// run on a branch whose main gained a config key after the branch's base.
/// The key is not in that diff; the two-end diff against main's tip, which
/// the brief used to name, shows it as removed.
#[test]
fn a_review_of_a_branch_behind_main_does_not_see_mains_later_key_as_removed() {
    let setup = Setup::new("review-merge-base");
    let mut config = setup.config();
    let reviewer = config.models[&(JobKind::Review, Tier::Normal)].clone();
    config
        .models
        .insert((JobKind::Behaviour, Tier::Normal), reviewer);
    let runner = LiveJobRunner::new(config);

    let repo = crate::testing::temp_path("review-behind-main");
    let _ = std::fs::remove_dir_all(&repo);
    std::fs::create_dir_all(&repo).unwrap();
    let git = |args: &[&str]| {
        let out = crate::testing::command(crate::testing::git())
            .current_dir(&repo)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    let commit = |file: &str, text: &str, message: &str| {
        std::fs::write(repo.join(file), text).unwrap();
        git(&["add", file]);
        git(&["commit", "--quiet", "-m", message]);
    };
    git(&["init", "--quiet", "-b", "main"]);
    commit("worker.toml", "path = \"/bin\"\n", "base");
    git(&["checkout", "--quiet", "-b", "branch"]);
    commit("feature.txt", "the branch's change\n", "branch");
    git(&["checkout", "--quiet", "main"]);
    commit(
        "worker.toml",
        "path = \"/bin\"\ntest_threads = 2\n",
        "main moves",
    );
    git(&["update-ref", "refs/remotes/origin/main", "main"]);
    git(&["checkout", "--quiet", "branch"]);

    // The tip-of-main diff reads main's key as the branch's removal.
    assert!(git(&["diff", "origin/main", "HEAD"]).contains("-test_threads = 2"));

    for kind in [JobKind::Review, JobKind::Behaviour] {
        let prompt = runner.prepare(&setup.spec(kind)).unwrap().prompt.unwrap();
        let named: Vec<&str> = prompt
            .split('`')
            .skip(1)
            .step_by(2)
            .filter(|span| span.starts_with("git diff "))
            // The code-review method's `origin/<base>...HEAD` is a pattern
            // with a placeholder, not a command to run (t-1210).
            .filter(|span| !span.contains('<'))
            .collect();
        assert_eq!(named.len(), 1, "{kind}: the diff the brief names: {prompt}");
        let args: Vec<&str> = named[0].split_whitespace().skip(1).collect();
        let diff = git(&args);
        assert!(diff.contains("+the branch's change"), "{kind}: {diff}");
        assert!(!diff.contains("test_threads"), "{kind}: {diff}");
    }
    let _ = std::fs::remove_dir_all(&repo);
}

/// The question pass runs after every claim and usually finds nothing, so its
/// brief, as `prepare` assembles it, stays short around the ticket: under 600
/// words for a `task`, which gets the stop rules of `questions-task.md`, and
/// under 250 for a `bug` or `sweep`. The description check
/// (`docs/design/descriptions.md`, section 3) is about 90 of them. The
/// `## How to end` section, the form every author brief ends with, is counted
/// on its own: under 500 words (t-2296 raised it from 325 to 400 for the
/// refused-command rule; t-2738 raised it for the form's limits and types).
#[test]
fn the_question_brief_is_short() {
    for (kind, limit) in [
        (TicketKind::Task, 600),
        (TicketKind::Bug, 250),
        (TicketKind::Sweep, 250),
    ] {
        let prompt = question_prompt(kind);
        let ticket = "Add the widget\n\nIt should hold three items.";
        assert!(prompt.contains(ticket), "{prompt}");
        let prompt = prompt.replace(ticket, "");
        let (body, end) = prompt
            .split_once("## How to end")
            .expect("the question brief ends through the tool");
        let words = body.split_whitespace().count();
        assert!(words < limit, "{kind:?}: {words} words");
        // The ticket's own part comes after the ending lines (t-1079).
        let (end, ticket) = end
            .split_once("## Ticket t-3")
            .expect("the ticket line comes last");
        assert!(ticket.trim().is_empty(), "{kind:?}: {ticket}");
        let words = end.split_whitespace().count();
        assert!(words < 500, "{kind:?}: how to end: {words} words");
    }
}

/// Only a `task` ticket's question brief adds the stop rules of
/// `questions-task.md`, just before its ending.
#[test]
fn only_a_task_question_brief_holds_the_stop_rules() {
    let section =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs/questions-task.md"))
            .unwrap();
    let task = question_prompt(TicketKind::Task);
    assert!(
        task.contains(&format!("{}\n\n## How to end", section.trim_end())),
        "{task}"
    );
    for kind in [TicketKind::Bug, TicketKind::Sweep] {
        assert!(
            !question_prompt(kind).contains("When a question may stop this ticket"),
            "{kind:?}"
        );
    }
}

/// The task rules stop only what a builder must not decide, send a stated
/// behaviour's document to the build, and tell the builder which reading to
/// take and where to name it.
#[test]
fn task_question_brief_carries_design_to_build() {
    let task = question_prompt(TicketKind::Task);
    for text in [
        "### When a question may stop this ticket",
        "The ticket contradicts itself or a design document",
        "Leave out every other question",
        "The builder takes the reading that fits the docs and the existing code",
        "never ask:",
        "which document owns the behaviour",
        "the build writes it into the owning document in the same pull request",
        "unless the ticket itself says its design must be agreed first",
        "whether to split a fix from the test, fake, helper or check it changes",
        "The ticket says its design must be agreed first. Quote that line.",
        "put the behaviour and its owning document in the form's optional `state`",
    ] {
        assert!(task.contains(text), "missing {text}: {task}");
    }
    let build =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs/build.md")).unwrap();
    assert!(build.contains("question pass names an owning document in its `state`"));
    assert!(build.contains("update that document with the ticket's behaviour"));
    assert!(build.contains("take the reading that fits the docs and the existing code"));
    assert!(build.contains("name that choice in the pull request"));
    let design = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/design/review-rounds.md"),
    )
    .unwrap();
    assert!(design.contains("### When a question may stop this ticket"));
}

/// The question brief `prepare` builds for a ticket of `kind`.
fn question_prompt(kind: TicketKind) -> String {
    let setup = Setup::new("questions");
    let mut config = setup.config();
    let reviewer = config.models[&(JobKind::Review, Tier::Normal)].clone();
    config
        .models
        .insert((JobKind::Questions, Tier::Normal), reviewer);
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        ticket_kind: kind,
        ..setup.spec(JobKind::Questions)
    };
    LiveJobRunner::new(config)
        .prepare(&spec)
        .unwrap()
        .prompt
        .unwrap()
}

/// t-553: a merge repair runs fmt and clippy and the tests of the files the
/// conflict touched, not the whole suite, and leaves main's own failures to
/// main.
#[test]
fn the_merge_brief_runs_the_check_and_the_touched_files_tests() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs/merge.md");
    let brief = fs::read_to_string(path).unwrap();
    assert!(
        brief.contains(
            "then clippy and the conflicted files' other tests through `yard slot run --`."
        )
    );
    assert!(brief.contains(
        "A failure in code identical to main's is main's, not yours: name it in `traps` and finish."
    ));
    assert!(!brief.contains("until it passes"));
    assert!(!brief.contains("committed and the check passes."));
    assert!(brief.contains("this branch has not yet passed its check"));
    assert!(brief.contains("no reviews are recorded"));
    assert!(brief.contains("The pre-merge branch"));
    assert!(brief.contains("a build or fix still has its unfinished work to do"));
    assert!(brief.contains("not a failure caused by your conflict resolution"));
    assert!(brief.contains("if you cannot establish that, do not treat it as unfinished work"));
    assert!(brief.contains("Name each such failure and its evidence in `state`"));
    assert!(brief.contains("This exception does not apply to a reviewed branch"));
    assert!(brief.contains("No check, review or test before the final merge is skipped"));
    assert!(brief.contains("fail only in the unchecked branch's own unfinished work as described above, named with evidence in `state`"));
}

/// t-2517: the rule for when a command takes a build slot is stated once, in
/// `briefs/host-cpu.md`, which lists its three parts. No brief or design doc
/// repeats the old "not sure, use a slot" test, which the list replaces.
#[test]
fn the_slot_rule_is_stated_once_in_the_host_cpu_list() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let list = fs::read_to_string(root.join("briefs/host-cpu.md")).unwrap();
    for part in [
        "**Yes: take a slot**",
        "**No: run it directly.**",
        "**Don't run these at all**",
    ] {
        assert!(list.contains(part), "host-cpu.md lacks {part}");
    }
    assert!(
        list.contains(
            "A lint the repo's own docs tell the job to run at the end is allowed, in a build slot."
        ),
        "host-cpu.md must allow the repo-required final lint"
    );
    let mut files = Vec::new();
    for dir in ["briefs", "deploy", "docs/design"] {
        files_under(&root.join(dir), &mut files);
    }
    let stale: Vec<_> = files
        .into_iter()
        .filter(|file| {
            let text = String::from_utf8_lossy(&fs::read(file).unwrap()).into_owned();
            [
                "not sure, use a slot",
                "not sure, uses a slot",
                "not sure, it uses a slot",
            ]
            .iter()
            .any(|old| text.contains(old))
        })
        .collect();
    assert!(stale.is_empty(), "old slot rule still stated: {stale:?}");
}

fn files_under(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files_under(&path, out);
        } else {
            out.push(path);
        }
    }
}

/// t-553: `reproduce.local` means reproduced on the job's own host, and
/// `ci_job` names the CI job it fails in; t-823: a `host` is preferred.
#[test]
fn the_diagnose_brief_reads_local_as_reproduced_here() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs/diagnose.md");
    let brief = fs::read_to_string(path).unwrap();
    assert!(brief.contains(
        "`local` (`true` when the failure reproduces on the host you ran on), and when `local` is `false`, where the fix can be proven: `host`, a host from the Hosts section below that runs where the bug shows, or else `ci_job`, the CI job in this repo's workflow files whose environment it fails in and that runs on pull requests, or `null` when none does. Prefer a host"
    ));
    assert!(!brief.contains("local check runs"));
}

/// t-2220: a diagnosis's reproduction runs the current code and can pass
/// once the bug is fixed; a command that only reads stored history (a past
/// ticket's events) is evidence, not a reproduction. The build is told to
/// make the reproduction pass, so one that no code change can pass parks it.
#[test]
fn the_diagnose_brief_requires_a_reproduction_that_runs_current_code() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs/diagnose.md");
    let brief = fs::read_to_string(path).unwrap();
    assert!(brief.contains(
        "It runs the current code and can pass once the bug is fixed: a command that only reads stored history, such as a past ticket's events, is evidence, not a reproduction."
    ));
}

/// t-553: the reviewer reads the tests the author's `check` names against
/// the diff, and a missing or weak test for a non-cosmetic claim is a finding.
#[test]
fn the_review_brief_checks_the_named_tests_against_the_diff() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs/review.md");
    let brief = fs::read_to_string(path).unwrap();
    for name in ["review.md", "review-behaviour.md", "review-merge.md"] {
        let text = fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("briefs")
                .join(name),
        )
        .unwrap();
        assert!(!text.contains("local check has already passed"), "{name}");
        assert!(
            text.contains("Don't lint, which the local check does before the push"),
            "{name}"
        );
    }
    assert!(brief.contains(
        "The author's `check` names the tests it ran: read each against the diff. A claim for which no test, at any layer, would fail if the claim were false is a `test_gap` finding, unless its failure would only be annoying or look slightly off; something untrue shown is never in that group."
    ));
}

/// t-424: Fiber's command reviewer read a review brief's "do not edit any
/// file" literally and refused the `yard job end` it asks for. Each brief
/// of a job that only answers (the reviews, the questions pass and the
/// verify), as rendered, states the one exception beside the rule, and ends
/// with the form on stdin so no file is written.
#[test]
fn each_review_brief_states_ending_the_job_as_the_one_exception_to_its_rule() {
    let setup = Setup::new("review-exception");
    let mut config = setup.config();
    let reviewer = config.models[&(JobKind::Review, Tier::Normal)].clone();
    for kind in [JobKind::Behaviour, JobKind::Questions] {
        config.models.insert((kind, Tier::Normal), reviewer.clone());
    }
    let runner = LiveJobRunner::new(config);
    let review = setup.spec(JobKind::Review);
    let merge = JobSpec {
        models: None,
        merge_review: Some("This branch (t-3): Widget".to_string()),
        ..review.clone()
    };
    for (name, spec) in [
        ("review", review),
        ("behaviour", setup.spec(JobKind::Behaviour)),
        ("merge review", merge),
        ("questions", setup.spec(JobKind::Questions)),
        ("verify", setup.spec(JobKind::Verify)),
    ] {
        let prompt = runner.prepare(&spec).unwrap().prompt.unwrap();
        let rule = prompt
            .lines()
            .find(|line| line.contains("do not edit any file"))
            .unwrap_or_else(|| panic!("{name}: no rule:\n{prompt}"));
        assert!(
            rule.contains("The one exception is ending the job")
                && rule.contains("`yard job end`")
                && rule.contains("`--form -`"),
            "{name}: {rule}"
        );
        let end = prompt.split("## How to end").nth(1).unwrap();
        assert!(
            end.contains("yard job end <outcome> --form - <<'EOF'"),
            "{name}"
        );
        assert!(!end.contains("--form <file>"), "{name}");
    }
}

/// repos.md, "A repo's own briefs": a job of a repo whose `briefs` holds a
/// `build.md` gets that file, a repo without one gets `[jobs] briefs`', and
/// an edit to the file reaches the next job's brief with no restart.
#[test]
fn a_repo_with_its_own_build_brief_gets_it_and_an_edit_reaches_the_next_job() {
    let setup = Setup::new("own-briefs");
    let own = setup.root.join("own-briefs");
    fs::create_dir_all(&own).unwrap();
    fs::write(own.join("build.md"), "# OWN-1 {{ticket}}\n\n{{brief}}\n").unwrap();
    let mut config = setup.config();
    let shared = config.briefs.shared.clone();
    config.briefs = crate::briefs::Briefs::new(&shared, Some(&own));
    config.models.insert(
        (JobKind::Fix, Tier::Normal),
        vec![entry("example/builder", "b")],
    );
    let repo = LiveJobRunner::new(config);
    let other = setup.runner();
    let build = setup.spec(JobKind::Build);

    let prompt = repo.prepare(&build).unwrap().prompt.unwrap();
    assert!(prompt.contains("# OWN-1 t-3"), "{prompt}");
    let prompt = other.prepare(&build).unwrap().prompt.unwrap();
    assert!(prompt.contains("# Build a ticket"), "{prompt}");
    // A file the repo's directory lacks is `[jobs] briefs`'.
    let prompt = repo
        .prepare(&setup.spec(JobKind::Fix))
        .unwrap()
        .prompt
        .unwrap();
    assert!(prompt.contains("# Fix review findings on"), "{prompt}");

    fs::write(own.join("build.md"), "# OWN-2 {{ticket}}\n").unwrap();
    let prompt = repo.prepare(&build).unwrap().prompt.unwrap();
    assert!(prompt.contains("# OWN-2 t-3"), "{prompt}");
}

/// repos.md, "A repo's own briefs": the order of a model job carries the
/// `ending.md` brief unfilled, a repo's own winning, and an edit reaches the
/// next order with no restart; no brief text for it is written in Rust.
#[test]
fn an_order_carries_the_ending_brief_a_repo_may_own() {
    let setup = Setup::new("own-ending");
    let own = setup.root.join("own-briefs");
    fs::create_dir_all(&own).unwrap();
    let shared = fs::read_to_string(setup.config().briefs.shared.join("ending.md")).unwrap();
    let mut config = setup.config();
    let base = config.briefs.shared.clone();
    config.briefs = crate::briefs::Briefs::new(&base, Some(&own));
    let repo = LiveJobRunner::new(config);
    let other = setup.runner();
    let build = setup.spec(JobKind::Build);
    assert_eq!(repo.prepare(&build).unwrap().ending, Some(shared.clone()));
    fs::write(own.join("ending.md"), "OWN-1 {{command}}\n").unwrap();
    assert_eq!(
        repo.prepare(&build).unwrap().ending.as_deref(),
        Some("OWN-1 {{command}}\n")
    );
    assert_eq!(other.prepare(&build).unwrap().ending, Some(shared));
    fs::write(own.join("ending.md"), "OWN-2\n").unwrap();
    assert_eq!(
        repo.prepare(&build).unwrap().ending.as_deref(),
        Some("OWN-2\n")
    );
}

/// t-649: the shipped build and fix briefs name no one repo's tools or
/// paths, and say to run every test in a changed test file.
#[test]
fn the_shipped_build_and_fix_briefs_name_no_one_repos_commands() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let rule = "When you change a test file, run every test in that file, not a filtered subset.";
    for name in ["build.md", "fix.md"] {
        let shipped = fs::read_to_string(root.join("briefs").join(name)).unwrap();
        for one_repo in [
            "`cargo test <module>`",
            "`cargo test --test",
            "console/check.sh",
        ] {
            assert!(!shipped.contains(one_repo), "{name}: {one_repo}");
        }
        assert!(!shipped.contains("cargo"), "{name}");
        assert!(shipped.contains(rule), "{name}");
    }
}

/// t-2296: a refused command the job does not need does not end the job. The
/// five briefs that can meet a refusal carry the same rule under their
/// `denied` bullet, and name where the job says what it went on without: the
/// branch's `left_out` for a build or fix, `traps` for a diagnosis or merge.
/// A question's form does not ask where to record a refusal it went on without.
#[test]
fn the_briefs_carry_on_past_a_refused_command_the_job_does_not_need() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let rule = "A command is needed when the ticket names it, or when without it you cannot make the change or prove it. When a refused command is not needed, such as tidying, carry on without it and end as you otherwise would. Never reword, split or wrap a refused command, or reach the same effect another way. A skipped test or check is never \"not needed\": a job that cannot prove its change still ends `denied`.";
    for (name, says) in [
        (
            "build.md",
            "also say here what it left out of the branch, and why.",
        ),
        (
            "fix.md",
            "also say here what it left out of the branch, and why.",
        ),
        (
            "diagnose.md",
            "name it in `traps`: the refusal, and what you went on without.",
        ),
        (
            "merge.md",
            "name it in `traps`: the refusal, and what you went on without.",
        ),
        ("questions.md", ""),
    ] {
        let brief = fs::read_to_string(root.join("briefs").join(name)).unwrap();
        assert!(brief.contains(rule), "{name}");
        if name == "build.md" || name == "fix.md" {
            let exception = "Exception: a refused final format, lint or scan goes in `left_out` and the job ends as otherwise; a final lint refused in this job or an earlier one goes in `left_out` and the job ends as `done` even when repairing a lint failure, because the local check runs it on the new head.";
            assert!(brief.contains(exception), "{name}");
            assert!(brief.contains("A refused test whose only failure is the sandbox refusing a Unix socket (`PermissionError: [Errno 1] Operation not permitted` from `socket.socket(socket.AF_UNIX)`) also goes in `left_out`, and the job ends as otherwise, when a dry run of `bash yard/scripts/lane-check.sh --dry-run`, given the files the branch changes against main, lists the suite that runs it. Those files are `git diff --name-only --no-renames origin/main` plus `git ls-files --others --exclude-standard`, read at the end of the job; name the test and that error line in `left_out`, and the local check still runs it on the new head."), "{name}");
            assert!(brief.contains("It is also `done` when its only refused test is one the Unix-socket exception of the `denied` rule covers, named in `left_out`."), "{name}");
        }
        if name == "merge.md" {
            assert!(brief.contains("or are refused only as the Unix-socket exception of the `denied` rule allows, named in `traps`."));
            assert!(brief.contains("Exception: a refused final format, lint or scan, including one refused in an earlier job of this session, goes in `traps` and the job commits the merge and ends as otherwise; the local check runs lint on the merged code before push."));
            assert!(brief.contains("A refused final format, lint or scan, including one refused in an earlier job of this session, does not stop the merge: name the refusal in `traps` and finish as otherwise."));
            assert!(brief.contains("A refused test still ends `denied`, except one whose only failure is the sandbox refusing a Unix socket (`PermissionError: [Errno 1] Operation not permitted` from `socket.socket(socket.AF_UNIX)`) when a dry run of `bash yard/scripts/lane-check.sh --dry-run`, given the files the merged head changes against main, lists the suite that runs it. Those files are `git diff --name-only --no-renames origin/main` plus `git ls-files --others --exclude-standard`, read once the resolution is staged. Then name the test and that error line in `traps`, commit the merge and end as otherwise; the local check still runs the test on the merged head."));
        }
        if says.is_empty() {
            assert!(
                !brief.contains("`left_out`") && !brief.contains("name it in `traps`"),
                "{name}"
            );
        } else {
            assert!(brief.contains(says), "{name}");
        }
    }
    let every_job = fs::read_to_string(root.join("briefs/every-job.md")).unwrap();
    assert!(every_job.contains("Build, fix and merge jobs have an exception for final format, lint and scan commands, and for a test refused only on a sandbox Unix socket that the local check runs, as their `denied` rules say."));
}
