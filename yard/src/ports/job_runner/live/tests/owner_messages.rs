//! An activation's owner messages reach its harness: each as a user message
//! of its own on Claude Code, and last in the one message a harness that
//! takes only one gets (`docs/design/harness.md`, "The owner's messages").

use super::*;

const TEXT: &str = "## How an activation works\n\nYard's text.\n";
const ONE: &str = "[yard] post P-5 by owner to flywheel:\nYes, go.";
const TWO: &str = "[yard] post P-7 by owner to flywheel:\nNot on Friday.";

fn activation(setup: &Setup, owner_messages: &[&str]) -> JobSpec {
    JobSpec {
        models: None,
        brief: TEXT.to_string(),
        activation: Some(crate::ports::job_runner::ActivationJob {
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
            owner_messages: owner_messages.iter().map(ToString::to_string).collect(),
        }),
        ..setup.spec(JobKind::Activation)
    }
}

/// The text of each user message on the stand-in's `n`th input.
fn user_messages(setup: &Setup, n: u32) -> Vec<String> {
    let file = setup.bin(&format!("claude-{n}.stdin"));
    wait_for_file(&file);
    fs::read_to_string(&file)
        .unwrap()
        .lines()
        .map(|line| {
            let line: Value = serde_json::from_str(line).unwrap();
            assert_eq!(line["type"], "user", "{line}");
            let content = &line["message"]["content"];
            let text = content.as_str().or(content[0]["text"].as_str());
            text.unwrap().to_string()
        })
        .collect()
}

#[test]
fn claude_gets_each_owner_message_as_its_own_user_message() {
    let setup = Setup::new("owner-messages-claude");
    let runner = LiveJobRunner::new(setup.harnessed(&[]));
    setup.record("DONE", "Settled.");
    fs::write(setup.bin("claude.lines"), "3").unwrap();
    let spec = activation(&setup, &[ONE, TWO]);
    let job = runner.start("t-0-activation-1-9", &spec).unwrap();
    runner.wait_for(&job, wait::bound()).unwrap();
    let sent = user_messages(&setup, 1);
    assert_eq!(sent.len(), 3, "{sent:?}");
    assert!(sent[0].contains("Yard's text."), "{sent:?}");
    assert!(!sent[0].contains("Yes, go."), "{sent:?}");
    assert_eq!(sent[1..], [ONE, TWO]);

    // A resume is given its own list, not the start's.
    fs::write(setup.bin("claude.lines"), "2").unwrap();
    let next = activation(&setup, &[TWO]);
    let job = runner
        .resume("t-0-activation-2-9", &job, &next, "What changed.")
        .unwrap();
    runner.wait_for(&job, wait::bound()).unwrap();
    let sent = user_messages(&setup, 2);
    assert_eq!(sent.len(), 2, "{sent:?}");
    assert!(sent[0].contains("What changed."), "{sent:?}");
    assert_eq!(sent[1], TWO);
}

/// The job's result says how many of the owner's messages Claude Code did not
/// replay, counted from the last.
#[test]
fn the_result_counts_the_owner_messages_claude_did_not_take() {
    let setup = Setup::new("owner-messages-unread");
    let runner = LiveJobRunner::new(setup.harnessed(&[]));
    fs::write(setup.bin("claude.lines"), "3").unwrap();
    let replay = serde_json::json!({
        "type": "user", "isReplay": true,
        "message": {"role": "user", "content": [{"type": "text", "text": ONE}]},
    });
    fs::write(setup.bin("claude.stdout"), format!("{replay}\n")).unwrap();
    fs::write(setup.bin("claude.exit"), "1").unwrap();
    let spec = activation(&setup, &[ONE, TWO]);
    let job = runner.start("t-0-activation-1-9", &spec).unwrap();
    runner.wait_for(&job, wait::bound()).unwrap();
    assert_eq!(runner.result(&job).unwrap().usage.owner_unread, Some(1));
}

/// The result says when a shell command failed a second time the same way:
/// from the harness's events, through `record.json`.
#[test]
fn the_result_says_when_a_command_failed_twice_alike() {
    let setup = Setup::new("repeated-error");
    let runner = LiveJobRunner::new(setup.harnessed(&[]));
    setup.record("DONE", "Settled.");
    let call = |id: &str| {
        let use_ = serde_json::json!({"type": "assistant", "message": {"content": [
            {"type": "tool_use", "id": id, "name": "Bash", "input": {"command": "make"}},
        ]}});
        let result = serde_json::json!({"type": "user", "message": {"content": [
            {"type": "tool_result", "tool_use_id": id, "is_error": true,
             "content": "Exit code 2"},
        ]}});
        format!("{use_}\n{result}\n")
    };
    fs::write(setup.bin("claude.stdout"), call("t1") + &call("t2")).unwrap();
    let spec = activation(&setup, &[]);
    let job = runner.start("t-0-activation-1-9", &spec).unwrap();
    runner.wait_for(&job, wait::bound()).unwrap();
    let usage = runner.result(&job).unwrap().usage;
    assert!(usage.repeated_error_at.is_some(), "{usage:?}");
}

#[test]
fn a_one_message_harness_gets_yards_text_then_the_owners_words_last() {
    let setup = Setup::new("owner-messages-grok");
    let program = setup.bin("grok");
    let stdin = setup.bin("grok.stdin");
    let argv = setup.bin("grok.argv");
    let env = setup.bin("grok.env");
    fs::write(
        &program,
        format!(
            "#!/bin/sh\n\
             if [ \"$2\" = \"--version\" ]; then echo grok-stub; exit 0; fi\n\
             printf '%s\\n' \"$@\" > '{}'\n\
             env > '{}'\n\
             cat > '{}'\n\
             echo '{{\"type\":\"text\",\"data\":\"ok\\n\\nSTATUS: DONE\"}}'\n\
             echo '{{\"type\":\"end\",\"stopReason\":\"end_turn\",\"sessionId\":\"c-1\"}}'\n",
            argv.display(),
            env.display(),
            stdin.display()
        ),
    )
    .unwrap();
    let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    fs::set_permissions(&program, mode).unwrap();
    let mut config = setup.harnessed(&[]);
    let mut harness = config.harness.table.remove("claude").unwrap();
    harness.program = program.display().to_string();
    config.harness.table.insert("grok".to_string(), harness);
    let runner = LiveJobRunner::new(config);
    let spec = activation(&setup, &[ONE, TWO]);
    let job = runner.start("t-0-activation-1-9", &spec).unwrap();
    runner.wait_for(&job, wait::bound()).unwrap();

    let sent = fs::read_to_string(&stdin).unwrap();
    assert!(sent.contains("Yard's text."), "{sent}");
    assert!(sent.ends_with(&format!("{ONE}\n\n{TWO}")), "{sent}");

    // A role's launch, as the started process got it.
    let argv = fs::read_to_string(&argv).unwrap();
    assert!(
        argv.contains("--permission-mode\nauto\n--no-memory\n"),
        "{argv}"
    );
    assert!(!argv.contains("--always-approve"), "{argv}");
    let env = fs::read_to_string(&env).unwrap();
    let var = |name: &str| {
        (env.lines())
            .find_map(|line| line.strip_prefix(&format!("{name}=")))
            .unwrap_or_else(|| panic!("no {name}: {env}"))
    };
    assert!(var("HOME").ends_with(".grok-home"), "{env}");
    assert_eq!(var("GROK_HOME"), format!("{}/.grok", var("HOME")));
    assert!(var("GROK_AUTH_PATH").ends_with("/.grok/auth.json"));
    assert!(!var("GROK_AUTH_PATH").starts_with(var("HOME")));
    assert_eq!(var("GROK_MANAGED_MCPS_ENABLED"), "false");
    assert_eq!(var("GROK_CLAUDE_MCPS_ENABLED"), "false");
    assert!(!env.contains("XAI_API_KEY="), "{env}");
}
