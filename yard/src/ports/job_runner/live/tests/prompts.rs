//! An activation's permission prompts go to the owner; a lane job gets no
//! prompt tool.

use super::*;

/// An activation on Claude Code gets yard's permission prompt tool. Each
/// call the harness makes is put to the owner by the ask command, its input
/// shown with its secrets removed; `allow` gives the harness the input as
/// it asked it, and `deny` the ruled message with the owner's note. Two
/// prompts are two requests, and the second is asked while the first
/// waits. The MCP client's timeout is above the wait (harness.md, H12). That
/// the wait holds the idle windows is `permission::tests` and the harness's
/// `a_hold_keeps_the_idle_windows_from_firing`, on clocks the tests move.
#[test]
fn an_activation_puts_its_permission_prompts_to_the_owner() {
    let setup = Setup::new("pm");
    let runner = setup.runner();
    setup.record("DONE", "Asked.");
    let key = "t-0-activation-1-9";
    let socket = setup
        .job_dir(key)
        .join(super::super::super::permission::ASK);
    // The stand-in plays the harness's side of MCP: it starts the server
    // its argv names and makes two calls at once.
    let calls = [
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}"#,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"permission","arguments":{"tool_name":"Bash","input":{"command":"echo role-token-for-9"},"tool_use_id":"a"}}}"#,
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"permission","arguments":{"tool_name":"Bash","input":{"command":"rm -rf build"},"tool_use_id":"b"}}}"#,
    ];
    let pre = format!(
        "printf '%s\\n' {} | {} supervise --permission-mcp {} > \"$dir/mcp-$n.out\"\n\
         printf '%s' \"$MCP_TOOL_TIMEOUT\" > \"$dir/run-$n.mcp\"\n",
        calls.map(|call| format!("'{call}'")).join(" "),
        p(&yard_binary()),
        p(&socket),
    );
    fs::write(setup.bin("claude.pre"), pre).unwrap();
    // The owner: allows the echo and denies the rm, with a note, each once
    // both requests have been made.
    let asked = setup.root.join("asked");
    fs::create_dir_all(&asked).unwrap();
    let ask = setup.root.join("ask.sh");
    fs::write(
        &ask,
        format!(
            "cat > {0}/$$.json\n\
             while [ \"$(ls {0} | wc -l)\" -lt 2 ]; do sleep 0.05; done\n\
             if grep -q rm {0}/$$.json; then echo '{{\"state\":\"denied\",\"note\":\"not the build\"}}'; \
             else echo '{{\"state\":\"allowed\"}}'; fi\n",
            p(&asked)
        ),
    )
    .unwrap();
    let spec = JobSpec {
        models: None,
        kind: JobKind::Activation,
        brief: "The brief.\n".to_string(),
        activation: Some(super::super::super::ActivationJob {
            id: 9,
            model: "example/role".to_string(),
            timeout_ms: 60_000,
            token: "role-token-for-9".to_string(),
            compact_window_tokens: 0,
            permission_wait_secs: Some(600),
            auto_mode_settings: None,
        }),
        ..setup.spec(JobKind::Activation)
    };
    let mut order = runner.prepare(&spec).unwrap();
    let permission = order.permission.as_mut().expect("an activation's order");
    assert_eq!(permission.wait_secs, 600);
    permission.ask = Some(vec!["sh".to_string(), p(&ask).to_string()]);
    let job = runner.launch(key, &order).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );

    let argv = fs::read_to_string(setup.bin("claude-1.argv")).unwrap();
    assert!(
        argv.contains("--permission-prompt-tool\nmcp__yard__permission\n"),
        "{argv}"
    );
    assert!(argv.contains("--mcp-config\n"), "{argv}");
    let timeout = fs::read_to_string(setup.bin("run-1.mcp")).unwrap();
    assert!(timeout.parse::<u64>().unwrap() > 600_000, "{timeout}");

    let mut requests: Vec<Value> = fs::read_dir(&asked)
        .unwrap()
        .map(|entry| {
            serde_json::from_str(&fs::read_to_string(entry.unwrap().path()).unwrap()).unwrap()
        })
        .collect();
    requests.sort_by_key(|request| request["input"].as_str().unwrap().to_string());
    assert_eq!(requests.len(), 2, "{requests:?}");
    assert_eq!(requests[0]["tool"], "Bash");
    let shown = requests[0]["input"].as_str().unwrap();
    assert!(!shown.contains("role-token-for-9"), "{shown}");
    assert_eq!(requests[0]["removed"], 1);
    assert_eq!(requests[1]["input"], r#"{"command":"rm -rf build"}"#);
    assert_eq!(requests[1]["removed"], 0);

    let out = fs::read_to_string(setup.bin("mcp-1.out")).unwrap();
    let replies: Vec<Value> = out
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(replies.len(), 3, "{out}");
    let answer = |id: i64| -> Value {
        let reply = replies.iter().find(|reply| reply["id"] == id).unwrap();
        let content = &reply["result"]["content"];
        assert_eq!(content.as_array().unwrap().len(), 1, "{reply}");
        assert_eq!(content[0]["type"], "text");
        serde_json::from_str(content[0]["text"].as_str().unwrap()).unwrap()
    };
    assert_eq!(
        answer(2),
        serde_json::json!({"behavior": "allow", "updatedInput": {"command": "echo role-token-for-9"}})
    );
    assert_eq!(
        answer(3),
        serde_json::json!({"behavior": "deny", "message": "Denied by the owner: not the build. Do not \
            retry this action in another form or in parts. Say what you could not do."})
    );
    assert!(!setup.job_dir(key).join("ask").exists());
}

/// An expired request and one over the limit are told the ruled message,
/// never the owner's deny.
#[test]
fn an_unanswered_prompt_gets_the_expiry_message() {
    let setup = Setup::new("pmx");
    let runner = setup.runner();
    setup.record("DONE", "Asked.");
    let key = "t-0-activation-1-9";
    let socket = setup
        .job_dir(key)
        .join(super::super::super::permission::ASK);
    let call = |id: i64, command: &str| {
        format!(
            r#"'{{"jsonrpc":"2.0","id":{id},"method":"tools/call","params":{{"name":"permission","arguments":{{"tool_name":"Bash","input":{{"command":"{command}"}}}}}}}}'"#
        )
    };
    let pre = format!(
        "printf '%s\\n' {} {} | {} supervise --permission-mcp {} > \"$dir/mcp-$n.out\"\n",
        call(1, "expire"),
        call(2, "limit"),
        p(&yard_binary()),
        p(&socket),
    );
    fs::write(setup.bin("claude.pre"), pre).unwrap();
    let ask = setup.root.join("ask.sh");
    fs::write(
        &ask,
        "if grep -q limit; then echo '{\"state\":\"over_limit\"}'; \
         else echo '{\"state\":\"expired\",\"why\":\"timeout\"}'; fi\n",
    )
    .unwrap();
    let spec = JobSpec {
        models: None,
        kind: JobKind::Activation,
        brief: "The brief.\n".to_string(),
        activation: Some(super::super::super::ActivationJob {
            id: 9,
            model: "example/role".to_string(),
            timeout_ms: 60_000,
            token: "role-token-for-9".to_string(),
            compact_window_tokens: 0,
            permission_wait_secs: Some(600),
            auto_mode_settings: None,
        }),
        ..setup.spec(JobKind::Activation)
    };
    let mut order = runner.prepare(&spec).unwrap();
    order.permission.as_mut().unwrap().ask = Some(vec!["sh".to_string(), p(&ask).to_string()]);
    let _witness = Witness::new(setup.job_dir(key));
    let job = runner.launch(key, &order).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    let out = fs::read_to_string(setup.bin("mcp-1.out")).unwrap();
    let message = |id: i64| -> String {
        let reply: Value = out
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .find(|reply| reply["id"] == id)
            .unwrap();
        let answer: Value =
            serde_json::from_str(reply["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(answer["behavior"], "deny");
        answer["message"].as_str().unwrap().to_string()
    };
    assert_eq!(
        message(1),
        "The owner has not answered in 10 minutes. This is not a refusal. Do not retry it in \
         this session, in this form or another; say what you could not do. It may be asked \
         again in a later session."
    );
    assert_eq!(
        message(2),
        "Too many requests are waiting for the owner; try again later. This is not a refusal. \
         Do not retry it in this session, in this form or another; say what you could not do. \
         It may be asked again in a later session."
    );
}

/// A job dir whose path is too long for the prompt socket does not start
/// the session with no prompt tool: the activation fails, and the harness
/// never runs.
#[test]
fn an_activation_that_cannot_bind_its_prompt_socket_does_not_start() {
    // The test's own root is long, whatever the temp root is: `temp_path`
    // cuts a long name, so the length comes from a dir below it.
    let setup = Setup::at(crate::testing::temp_path("live-long").join("x".repeat(100)));
    let runner = setup.runner();
    setup.record("DONE", "Asked.");
    let key = "t-0-activation-1-9";
    assert!(setup.job_dir(key).join("ask").as_os_str().len() > 120);
    let spec = JobSpec {
        models: None,
        kind: JobKind::Activation,
        brief: "The brief.\n".to_string(),
        activation: Some(super::super::super::ActivationJob {
            id: 9,
            model: "example/role".to_string(),
            timeout_ms: 60_000,
            token: "role-token-for-9".to_string(),
            compact_window_tokens: 0,
            permission_wait_secs: Some(600),
            auto_mode_settings: None,
        }),
        ..setup.spec(JobKind::Activation)
    };
    let order = runner.prepare(&spec).unwrap();
    let job = runner.launch(key, &order).unwrap();
    assert_ne!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    assert!(
        !setup.bin("claude-1.argv").exists(),
        "the session started with no way to ask the owner"
    );
    let stderr = fs::read_to_string(setup.job_dir(key).join("stderr")).unwrap();
    assert!(stderr.contains("no permission prompt socket"), "{stderr}");
}

/// A lane job is started with no prompt tool: its order carries no
/// permission, so no request can be made for it (harness.md, H12).
#[test]
fn a_lane_job_gets_no_prompt_tool() {
    let setup = Setup::new("pml");
    let runner = setup.runner();
    setup.record("DONE", "Built.");
    let spec = setup.spec(JobKind::Build);
    assert_eq!(runner.prepare(&spec).unwrap().permission, None);
    let job = runner.start("t-3-build-1-1", &spec).unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    let argv = fs::read_to_string(setup.bin("claude-1.argv")).unwrap();
    assert!(!argv.contains("--permission-prompt-tool"), "{argv}");
    assert!(!argv.contains("--mcp-config"), "{argv}");
    assert!(!setup.job_dir("t-3-build-1-1").join("ask").exists());
}
