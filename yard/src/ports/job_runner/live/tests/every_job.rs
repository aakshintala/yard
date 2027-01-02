//! The `every-job.md` section (`docs/design/harness.md`, section 1): every
//! model session yardd starts is told to run its commands in the foreground,
//! on every harness, whatever `carries_env` says.

use super::*;

/// `every-job.md` then `host-cpu.md`, as a session is sent them.
fn section(setup: &Setup, author: bool) -> String {
    let shared = &setup.config().briefs.shared;
    let read = |name: &str| fs::read_to_string(shared.join(name)).unwrap();
    let mut text = format!(
        "{}\n\n{}",
        read(EVERY_JOB_BRIEF).trim_end(),
        read(HOST_CPU_BRIEF).trim_end()
    );
    if author {
        text.push_str(&format!("\n\n{}", read(JOB_WORKTREE_BRIEF).trim_end()));
    }
    text
}

fn runner(setup: &Setup, carries_env: bool) -> LiveJobRunner {
    let mut config = setup.harnessed(&[]);
    for harness in config.harness.table.values_mut() {
        harness.carries_env = carries_env;
    }
    LiveJobRunner::new(config)
}

fn activation(setup: &Setup) -> JobSpec {
    JobSpec {
        models: None,
        kind: JobKind::Activation,
        brief: "## How an activation works\n\nThe brief.\n".to_string(),
        activation: Some(crate::ports::job_runner::ActivationJob {
            warm_up: false,
            command_output_max_chars: None,
            outputs: None,
            id: 9,
            model: "example/role:high".to_string(),
            timeout_ms: 60_000,
            token: "role-token-for-9".to_string(),
            compact_window_tokens: 120_000,
            prompt_cache: None,
            role_tools: None,
            auto_mode_settings: None,
            owner_messages: Vec::new(),
        }),
        ..setup.spec(JobKind::Activation)
    }
}

/// A job kind's prompt on a harness that carries the environment, one on a
/// harness that does not, and an activation's all carry the section in the
/// order, beside the prompt and not in it.
#[test]
fn every_model_sessions_order_carries_the_foreground_rule() {
    let setup = Setup::new("every-job");
    let section = section(&setup, true);
    assert!(section.contains("in the foreground"), "{section}");
    assert!(
        section.contains("Reviewer, behaviour and verify jobs also cannot run `yard ticket new`; author-side jobs may file a plain follow-up ticket."),
        "{section}"
    );
    assert!(
        !section.contains("cannot run `yard query` or `yard ticket new`"),
        "{section}"
    );
    assert!(
        section.contains("never end a turn waiting on a background task or monitor"),
        "{section}"
    );
    let build = setup.spec(JobKind::Build);
    for carries_env in [true, false] {
        let order = runner(&setup, carries_env).prepare(&build).unwrap();
        assert_eq!(
            order.every_job.as_deref(),
            Some(format!("{section}\n").as_str())
        );
    }
    let order = runner(&setup, true).prepare(&activation(&setup)).unwrap();
    assert!(order.every_job.is_some());
    assert!(
        order
            .prompt
            .unwrap()
            .starts_with("## How an activation works")
    );
}

#[test]
fn verify_is_told_to_correct_rejected_arguments() {
    let setup = Setup::new("verify-argument-errors");
    let mut config = setup.harnessed(&[]);
    let reviewer = config.models[&(JobKind::Review, Tier::Normal)].clone();
    config
        .models
        .insert((JobKind::Verify, Tier::Normal), reviewer);
    let order = LiveJobRunner::new(config)
        .prepare(&setup.spec(JobKind::Verify))
        .unwrap();
    let section = order.every_job.unwrap();
    assert!(
        section.contains("unknown target"),
        "verify lacks argument-error guidance: {section}"
    );
    assert!(
        section.contains(
            "The no-retry rule is for a permission guard, the sandbox or a reviewer saying no."
        ),
        "verify lacks the guard distinction: {section}"
    );
    assert!(
        section.contains("correct the name or option and run the command again"),
        "verify is not told to correct and rerun: {section}"
    );
    assert!(
        section.contains("Never report such a mistake as `environment` or `denied`."),
        "verify may report an argument error as a stop: {section}"
    );
}

#[test]
fn fiber_role_gets_network_instruction_without_changing_other_sessions() {
    let setup = Setup::new("fiber-role-network");
    let mut config = setup.harnessed(&[]);
    let fiber = config.harness.table.remove("claude").unwrap();
    config.harness.table.insert("fiber".into(), fiber);
    let runner = LiveJobRunner::new(config);
    let spec = activation(&setup);
    let order = runner.prepare(&spec).unwrap();
    let section = order.every_job.unwrap();
    assert!(
        section.contains("For every `yard` command, set `unconfined: true`"),
        "{section}"
    );
    assert!(section.contains("skip the reviewer"));
    assert!(section.contains("each `yard` command on its own"));
    assert!(section.contains("flags after the subcommand"));
    assert!(section.contains("--text-file"));
    assert!(
        section.contains("Keep the sandbox on for all other commands"),
        "{section}"
    );
    assert!(
        section.contains(
            "Write every file the role makes in the folder it starts in, never in `/tmp`"
        ),
        "{section}"
    );
    let mut warm = spec.clone();
    warm.activation.as_mut().unwrap().warm_up = true;
    assert!(runner.prepare(&warm).unwrap().every_job.is_none());
    let claude = LiveJobRunner::new(setup.harnessed(&[]))
        .prepare(&spec)
        .unwrap();
    let claude = claude.every_job.unwrap();
    assert!(!claude.contains("unconfined: true"));
    assert!(!claude.contains("never in `/tmp`"), "{claude}");
}

/// A cache warm-up (t-2267) sends its one message alone, and reaches `yardd`
/// as nobody.
#[test]
fn a_cache_warm_up_gets_no_section_and_no_token() {
    let setup = Setup::new("every-job-warm-up");
    for token in [None, Some(LaneToken("warm-up-lane-token".to_string()))] {
        let mut spec = activation(&setup);
        spec.activation.as_mut().unwrap().warm_up = true;
        spec.token = token;
        let order = runner(&setup, true).prepare(&spec).unwrap();
        assert!(order.warm_up);
        assert_eq!(order.every_job, None);
        assert!(order.token.is_none());
        let names: Vec<&str> = order.env.iter().map(|(name, _)| name.as_str()).collect();
        assert!(!names.contains(&"YARD_TOKEN"), "{names:?}");
        assert!(!names.contains(&"YARD_ACTIVATION"), "{names:?}");
    }
}

/// What the harness is sent as its prompt: the stand-in keeps its first
/// stdin line, a message whose longest string is the prompt.
pub(super) fn delivered(setup: &Setup, n: u32) -> String {
    fn longest(value: &serde_json::Value, best: &mut String) {
        match value {
            serde_json::Value::String(text) if text.len() > best.len() => *best = text.clone(),
            serde_json::Value::Array(items) => items.iter().for_each(|v| longest(v, best)),
            serde_json::Value::Object(map) => map.values().for_each(|v| longest(v, best)),
            _ => {}
        }
    }
    let file = setup.bin(&format!("claude-{n}.stdin"));
    wait_for_file(&file);
    let message: serde_json::Value =
        serde_json::from_str(fs::read_to_string(&file).unwrap().trim()).unwrap();
    let mut prompt = String::new();
    longest(&message, &mut prompt);
    prompt
}

/// The prompt a harness gets starts with the section on a harness that
/// carries the environment and on one that does not, where the ending's
/// lines come last; a resumed session and an activation get it too. It is
/// the same for every job, so it leads the shared prefix (t-1079).
#[test]
fn the_prompt_the_harness_gets_starts_with_the_section_on_every_harness() {
    for carries_env in [true, false] {
        let setup = Setup::new(if carries_env {
            "every-job-env"
        } else {
            "every-job-no-env"
        });
        let head = format!("{}\n\n", section(&setup, true));
        setup.record("DONE", "Done.");
        let runner = runner(&setup, carries_env);
        let mut build = setup.spec(JobKind::Build);
        build.token = Some(crate::ports::job_runner::LaneToken(
            "yard_lane_x".to_string(),
        ));
        let job = runner.start("t-3-build-1-1", &build).unwrap();
        runner.wait_for(&job, wait::bound()).unwrap();
        let sent = delivered(&setup, 1);
        // The ending's static rules follow the section, before the brief.
        let rules = match carries_env {
            true => "",
            false => "## Ending the job and building\n\n",
        };
        assert!(sent.starts_with(&format!("{head}{rules}")), "{sent}");
        assert!(sent.contains("# Build a ticket\n"), "{sent}");
        assert_eq!(sent.contains("this job's key:"), !carries_env, "{sent}");
        if !carries_env {
            assert!(sent.find("## Ticket t-3") < sent.find("## Ending this job"));
        }
        // A resume replaces the prepared prompt, and still starts with it.
        let resumed = runner
            .resume("t-3-build-1-2", &job, &build, "Carry on.")
            .unwrap();
        runner.wait_for(&resumed, wait::bound()).unwrap();
        let sent = delivered(&setup, 2);
        assert!(sent.starts_with(&format!("{head}{rules}")), "{sent}");
        match carries_env {
            true => assert!(sent.starts_with(&format!("{head}Carry on.")), "{sent}"),
            false => assert!(
                sent.contains("\n\nCarry on.\n\n## Ending this job"),
                "{sent}"
            ),
        }
        // An activation's. On a harness that does not carry the
        // environment an activation fails before this change (`ending`
        // finds no brief in its order), so only the first is run.
        if carries_env {
            let job = runner
                .start("t-0-activation-1000-9", &activation(&setup))
                .unwrap();
            runner.wait_for(&job, wait::bound()).unwrap();
            // The harness adds its status-line instruction after the prompt.
            let sent = delivered(&setup, 3);
            assert!(
                sent.starts_with(&format!(
                    "{}\n\n## How an activation works",
                    section(&setup, false)
                )),
                "{sent}"
            );
        }
    }
}

/// A repo's own `briefs` directory replaces the section, as any brief; a job
/// that runs no model gets no prompt.
#[test]
fn a_repo_may_own_the_section_and_a_check_gets_none() {
    let setup = Setup::new("every-job-own");
    let own = setup.root.join("own-briefs");
    fs::create_dir_all(&own).unwrap();
    fs::write(own.join(EVERY_JOB_BRIEF), "OWN RULE\n").unwrap();
    let mut config = setup.harnessed(&[]);
    let base = config.briefs.shared.clone();
    config.briefs = crate::briefs::Briefs::new(&base, Some(&own));
    let repo = LiveJobRunner::new(config);
    let order = repo.prepare(&setup.spec(JobKind::Build)).unwrap();
    // The repo's file replaces `every-job.md`, never the CPU rule.
    let sent = order.every_job.unwrap();
    assert!(sent.starts_with("OWN RULE\n\n"), "{sent}");
    assert!(
        !sent.contains("never end a turn waiting on a background task or monitor"),
        "{sent}"
    );
    assert!(sent.contains("Never load its CPU on purpose"), "{sent}");
    assert!(sent.contains("nobody else's work is in them"), "{sent}");
    assert!(sent.ends_with("\n"), "{sent}");
    let check = repo.prepare(&setup.spec(JobKind::Check)).unwrap();
    assert_eq!(check.prompt, None);
    assert_eq!(check.every_job, None);
}

#[test]
fn worktree_permission_only_reaches_ticket_authors() {
    let setup = Setup::new("job-worktree-permission");
    let mut config = setup.harnessed(&[]);
    let model = config.models[&(JobKind::Build, Tier::Normal)].clone();
    let reviewer = config.models[&(JobKind::Review, Tier::Normal)].clone();
    for kind in [JobKind::Diagnose, JobKind::Fix, JobKind::Plan] {
        config.models.insert((kind, Tier::Normal), model.clone());
    }
    for kind in [
        JobKind::Behaviour,
        JobKind::Questions,
        JobKind::Verify,
        JobKind::PlanVerify,
    ] {
        config.models.insert((kind, Tier::Normal), reviewer.clone());
    }
    let runner = LiveJobRunner::new(config);
    let permission =
        fs::read_to_string(setup.config().briefs.shared.join(JOB_WORKTREE_BRIEF)).unwrap();
    for kind in [
        JobKind::Build,
        JobKind::Fix,
        JobKind::Diagnose,
        JobKind::Review,
        JobKind::Behaviour,
        JobKind::Questions,
        JobKind::Verify,
        JobKind::Plan,
        JobKind::PlanVerify,
    ] {
        let order = runner.prepare(&setup.spec(kind)).unwrap();
        let section = order.every_job.unwrap();
        assert_eq!(
            section.contains(permission.trim_end()),
            matches!(kind, JobKind::Build | JobKind::Fix | JobKind::Diagnose),
            "{kind:?}: {section}"
        );
    }
    let merge = JobSpec {
        conflict: Some(MergeConflict {
            main: CommitSha("abc123".to_string()),
            files: vec!["src/lib.rs".to_string()],
            generated: Vec::new(),
        }),
        ..setup.spec(JobKind::Fix)
    };
    let order = runner.prepare(&merge).unwrap();
    assert!(order.prompt.unwrap().contains("# Finish the merge"));
    assert!(order.every_job.unwrap().contains(permission.trim_end()));
    let text = permission.replace('\n', " ");
    for rule in [
        "keep any earlier work the ticket still needs",
        "Never push",
        "git directory this worktree shares with its clone",
        "not credentials",
        "not downloading and running a program",
    ] {
        assert!(text.contains(rule), "{rule}: {text}");
    }
}

/// A lane shares its host with other lanes' builds (t-979): the section
/// forbids loading its CPU on purpose, and points a flake that needs load
/// at `yard slot run` with more test threads or repeated runs.
#[test]
fn the_section_forbids_loading_the_hosts_cpu() {
    let setup = Setup::new("every-job-cpu");
    let section = section(&setup, false).replace('\n', " ");
    assert!(
        section.contains("unless your ticket, your brief or the repo's own docs ask for one"),
        "{section}"
    );
    for rule in [
        "Never load its CPU on purpose: no busy loop, no stress tool, and no spawning one process per core",
        "run the test inside `yard slot run` with a higher `RUST_TEST_THREADS` or run it repeatedly there",
    ] {
        assert!(section.contains(rule), "no `{rule}` in: {section}");
    }
    // The rule reaches the prompt of every harness, after the foreground rule.
    let build = setup.spec(JobKind::Build);
    for carries_env in [true, false] {
        let sent = runner(&setup, carries_env)
            .prepare(&build)
            .unwrap()
            .every_job
            .unwrap();
        assert!(sent.contains("in the foreground"), "{sent}");
        assert!(sent.replace('\n', " ").contains("no busy loop"), "{sent}");
    }
    // A diagnose job must not stop work merely because the slot wait timed out.
    let mut config = setup.harnessed(&[]);
    let model = config.models[&(JobKind::Build, Tier::Normal)].clone();
    config
        .models
        .insert((JobKind::Diagnose, Tier::Normal), model);
    let sent = LiveJobRunner::new(config)
        .prepare(&setup.spec(JobKind::Diagnose))
        .unwrap()
        .every_job
        .unwrap();
    assert!(
        sent.contains("`no build slot within ...` is never a reason to stop or report blocked: run the same command again, in the foreground, as often as it takes."),
        "{sent}"
    );
}
