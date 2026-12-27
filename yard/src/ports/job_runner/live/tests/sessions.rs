//! Harness sessions resumed and compacted (`docs/design/harness.md`).

use super::*;

/// H2: a resume continues the first job's harness session with the prompt
/// it is given, as a new job under its own key. A job with no session to
/// resume fails the resume before any job dir exists, so the fresh start under
/// that key starts a new session.
#[test]
fn a_resume_continues_the_first_jobs_harness_session() {
    let setup = Setup::new("resume");
    let runner = setup.runner();
    setup.record("DONE", "I read the diff and found nothing.\n");
    let spec = setup.spec(JobKind::Review);

    let first = runner.start("t-3-review-1-1", &spec).unwrap();
    wait_for_file(&setup.root.join("state/t-3-review-1-1/exit"));
    assert!(runner.can_resume(&first));

    setup.record("DONE", "Recorded it.\n");
    let second = runner
        .resume("t-3-review-1-2", &first, &spec, "Reply with the block.")
        .unwrap();
    assert_eq!(second, JobHandle("t-3-review-1-2".to_string()));
    wait_for_file(&setup.root.join("state/t-3-review-1-2/exit"));
    let argv = fs::read_to_string(setup.bin("claude-2.argv")).unwrap();
    assert!(argv.contains("--resume\nsession-1\n"), "{argv}");
    assert!(argv.contains("--model\nexample/reviewer\n"), "{argv}");
    let stdin = fs::read_to_string(setup.bin("claude-2.stdin")).unwrap();
    assert!(stdin.contains("Reply with the block."), "{stdin}");
    let prompt = setup.root.join("state/t-3-review-1-2/prompt.md");
    assert_eq!(fs::read_to_string(prompt).unwrap(), "Reply with the block.");
    assert_eq!(
        runner.wait_for(&second, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    assert_eq!(runner.result(&second).unwrap().output, JobOutput::None);

    // A job that never started has no session: the resume fails and leaves no
    // job dir, so a start under the same key is a fresh session.
    let gone = JobHandle("t-3-review-1-7".to_string());
    assert!(!runner.can_resume(&gone));
    assert!(
        runner
            .resume("t-3-review-1-8", &gone, &spec, "ask")
            .is_err()
    );
    assert!(!setup.root.join("state/t-3-review-1-8").exists());
    runner.start("t-3-review-1-8", &spec).unwrap();
    wait_for_file(&setup.root.join("state/t-3-review-1-8/exit"));
    let argv = fs::read_to_string(setup.bin("claude-3.argv")).unwrap();
    assert!(!argv.contains("--resume"), "{argv}");
    assert!(argv.contains("--session-id\n"), "{argv}");
}

/// pipeline.md section 4: a node that resumes the lane's session is sent
/// its ask, its own input (the findings) and how to end, with what is new on
/// the ticket in place of the ticket and the repo docs, which the session
/// read already. A repair resumed is sent the failure first, the same way.
#[test]
fn a_resumed_node_is_sent_its_ask_its_input_what_is_new_and_how_to_end() {
    let setup = Setup::new("resumed");
    let mut config = setup.config();
    config.models.insert(
        (JobKind::Fix, Tier::Normal),
        vec![entry("example/builder", "b")],
    );
    let runner = LiveJobRunner::new(config);
    let news = "## Amendments since your last prompt\n\n- D-3-2 by surveyor: NEWS-4c1";
    let mut fix = setup.spec(JobKind::Fix);
    fix.docs = "## Repo docs\n\nDOCS-4c2".to_string();
    fix.lane.news = Some(news.to_string());
    let prompt = runner.prepare(&fix).unwrap().prompt.unwrap();
    assert!(prompt.starts_with("# Fix review findings on"), "{prompt}");
    assert!(
        prompt.contains("The widget drops its fourth item."),
        "{prompt}"
    );
    assert!(prompt.contains("NEWS-4c1"), "{prompt}");
    assert!(prompt.contains("from earlier in this session"), "{prompt}");
    assert!(prompt.contains("## How to end"), "{prompt}");
    assert!(prompt.contains("`claims`"), "{prompt}");
    assert!(!prompt.contains("It should hold three items."), "{prompt}");
    assert!(!prompt.contains("DOCS-4c2"), "{prompt}");

    let log = setup.root.join("state/t-3-check-1-1/stdout");
    fs::create_dir_all(log.parent().unwrap()).unwrap();
    fs::write(&log, "line 1\nTAIL-4c3").unwrap();
    let mut repair = JobSpec {
        repair: Some(CheckFailure {
            tests: vec!["widgets::holds_three".to_string()],
            log: log.display().to_string(),
            running: None,
        }),
        ..setup.spec(JobKind::Build)
    };
    repair.lane.news = Some(news.to_string());
    let prompt = runner.prepare(&repair).unwrap().prompt.unwrap();
    assert!(
        prompt.starts_with("## Repairing the local check"),
        "{prompt}"
    );
    assert!(prompt.contains("## The local check failed"), "{prompt}");
    assert!(prompt.contains("- `widgets::holds_three`\n"), "{prompt}");
    assert!(prompt.contains("TAIL-4c3"), "{prompt}");
    assert!(prompt.contains("NEWS-4c1"), "{prompt}");
    assert!(prompt.contains("## How to end"), "{prompt}");
    assert!(!prompt.contains("# Build"), "{prompt}");
    // The ending lines alone: the ticket after them in the brief is not sent.
    assert!(!prompt.contains("## Ticket"), "{prompt}");
    assert!(!prompt.contains("It should hold three items."), "{prompt}");
    assert!(!prompt.contains("{{"), "{prompt}");
}

/// pipeline.md section 4: a job of the lane's session runs with its window
/// in the harness's environment, and when the harness compacts the session
/// the supervisor gives it the brief again, word for word.
#[test]
fn a_lane_job_compacts_at_its_window_and_is_given_its_brief_after_a_compaction() {
    let setup = Setup::new("restore");
    let stream = recorded("clean-end.stdout");
    let (result, before): (Vec<&str>, Vec<&str>) = stream
        .lines()
        .partition(|line| line.contains("\"type\":\"result\""));
    let compacted = recorded("compaction.stdout")
        .lines()
        .find(|line| line.contains("\"compact_boundary\""))
        .unwrap()
        .to_string();
    fs::write(
        setup.bin("claude.before"),
        before.join("\n") + "\n" + &compacted + "\n",
    )
    .unwrap();
    fs::write(setup.bin("claude.after"), result.join("\n") + "\n").unwrap();
    fs::write(
        setup.bin("claude.pre"),
        "printf '%s' \"${CLAUDE_CODE_AUTO_COMPACT_WINDOW-unset}\" > \"$dir/claude.window\"\n\
         printf '%s\\n' \"$@\" > \"$dir/claude.args\"\n\
         cat \"$dir/claude.before\"\n\
         IFS= read -r m\n\
         printf '%s\\n' \"$m\" > \"$dir/claude.read\"\n\
         printf '%s\\n' \"$m\" | sed 's/^{/{\"isReplay\":true,/'\n\
         cat \"$dir/claude.after\"\n\
         exit 0\n",
    )
    .unwrap();
    let runner = LiveJobRunner::new(setup.harnessed(&[]));
    let mut spec = setup.spec(JobKind::Build);
    spec.lane.restore = Some("## Ticket t-3\n\nRESTORE-5d1".to_string());
    spec.lane.compact_window_tokens = Some(120_000);
    let job = runner.start("t-3-build-1-1", &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );

    assert_eq!(
        fs::read_to_string(setup.bin("claude.window")).unwrap(),
        "120000"
    );
    // The harness keeps the session's file for `[jobs] session_keep_days`.
    let args = fs::read_to_string(setup.bin("claude.args")).unwrap();
    let args: Vec<&str> = args.lines().collect();
    let at = args.iter().position(|arg| *arg == "--settings").unwrap();
    assert_eq!(args[at + 1], "{\"cleanupPeriodDays\":60}", "{args:?}");
    let read: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(setup.bin("claude.read")).unwrap()).unwrap();
    let text = read["message"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("compacted"), "{text}");
    assert!(text.ends_with("## Ticket t-3\n\nRESTORE-5d1"), "{text}");
    // Given mid-run: no extra turn.
    assert_eq!(setup.runs(), 1);
}

/// roles.md section 1: `prompt_cache = "5m"` sets `FORCE_PROMPT_CACHING_5M`
/// on a role's activation, fresh and resumed; unset and `"1h"` set nothing.
#[test]
fn a_five_minute_cache_sets_the_variable_on_a_fresh_and_a_resumed_activation() {
    let setup = Setup::new("prompt-cache");
    let runner = setup.runner();
    setup.record("DONE", "Settled.\n");
    let activation = |id: i64, prompt_cache: Option<&str>| JobSpec {
        models: None,
        head: None,
        kind: JobKind::Activation,
        brief: "## How an activation works\n\nThe brief.\n".to_string(),
        activation: Some(super::super::super::ActivationJob {
            warm_up: false,
            command_output_max_chars: None,
            outputs: None,
            id,
            model: "example/role:high".to_string(),
            timeout_ms: 60_000,
            token: format!("role-token-for-{id}"),
            compact_window_tokens: 120_000,
            prompt_cache: prompt_cache.map(str::to_string),
            role_tools: None,
            auto_mode_settings: None,
            owner_messages: Vec::new(),
        }),
        ..setup.spec(JobKind::Activation)
    };
    let run = |key: &str, spec: &JobSpec| {
        let job = runner.start(key, spec).unwrap();
        wait_for_file(&setup.root.join(format!("state/{key}/exit")));
        assert_eq!(
            runner.wait_for(&job, wait::bound()).unwrap(),
            Some(JobState::Succeeded)
        );
        job
    };
    let read = |n: usize| fs::read_to_string(setup.bin(&format!("run-{n}.cache5m"))).unwrap();

    // Fresh under `5m`, then resumed: both set the variable.
    let five = activation(9, Some("5m"));
    let first = run("t-0-activation-1-9", &five);
    assert_eq!(read(1), "1");
    let next = runner
        .resume("t-0-activation-2-9", &first, &five, "What changed.")
        .unwrap();
    wait_for_file(&setup.root.join("state/t-0-activation-2-9/exit"));
    assert_eq!(
        runner.wait_for(&next, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    assert_eq!(read(2), "1");
    let argv = fs::read_to_string(setup.bin("claude-2.argv")).unwrap();
    assert!(argv.contains("--resume\n"), "{argv}");

    // Unset and `1h` set nothing.
    run("t-0-activation-3-9", &activation(9, None));
    assert_eq!(read(3), "unset");
    run("t-0-activation-4-9", &activation(9, Some("1h")));
    assert_eq!(read(4), "unset");
}
