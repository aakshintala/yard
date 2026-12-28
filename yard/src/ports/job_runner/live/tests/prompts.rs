//! No job is given a permission prompt tool (t-1183): neither an
//! activation nor a lane job starts with one.

use super::*;

/// An activation on Claude Code starts with no permission prompt tool, no
/// MCP config naming yard and no MCP client timeout.
#[test]
fn an_activation_gets_no_prompt_tool() {
    let setup = Setup::new("pm");
    let runner = setup.runner();
    setup.record("DONE", "Asked.");
    let key = "t-0-activation-1-9";
    fs::write(
        setup.bin("claude.pre"),
        "printf '%s' \"${MCP_TOOL_TIMEOUT-unset}\" > \"$dir/run-$n.mcp\"\n",
    )
    .unwrap();
    let spec = JobSpec {
        models: None,
        kind: JobKind::Activation,
        brief: "The brief.\n".to_string(),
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
    let order = runner.prepare(&spec).unwrap();
    let job = runner.launch(key, &order).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    let argv = fs::read_to_string(setup.bin("claude-1.argv")).unwrap();
    assert!(!argv.contains("--permission-prompt-tool"), "{argv}");
    assert!(!argv.contains("--mcp-config"), "{argv}");
    let timeout = fs::read_to_string(setup.bin("run-1.mcp")).unwrap();
    assert_eq!(timeout, "unset");
    assert!(!setup.job_dir(key).join("ask").exists());
}

/// A lane job is started with no prompt tool.
#[test]
fn a_lane_job_gets_no_prompt_tool() {
    let setup = Setup::new("pml");
    let runner = setup.runner();
    setup.record("DONE", "Built.");
    let spec = setup.spec(JobKind::Build);
    let job = runner.start("t-3-build-1-1", &spec).unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    let argv = fs::read_to_string(setup.bin("claude-1.argv")).unwrap();
    assert!(!argv.contains("--permission-prompt-tool"), "{argv}");
    assert!(!argv.contains("--mcp-config"), "{argv}");
    assert!(!setup.job_dir("t-3-build-1-1").join("ask").exists());
}
