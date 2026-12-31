use super::*;
use crate::{Driver, Ended, Startup, SystemClock};
use std::time::Duration;

fn spec(program: &str) -> Spec {
    Spec {
        driver: Driver::Antigravity,
        program: program.into(),
        cwd: crate::hermetic::temp_root().to_path_buf(),
        model: "gemini-test".into(),
        effort: None,
        prompt: "work".into(),
        owner_messages: Vec::new(),
        status: false,
        env: Vec::new(),
        resume: None,
        idle: Duration::from_secs(60),
        tool_idle: Duration::from_secs(60),
        deadline: None,
        grace: Duration::from_secs(2),
        keep_days: None,
        compact_tokens: None,
        startup: Some(Startup::default()),
        resume_same_level: false,
    }
}

#[test]
fn a_role_launch_holds_each_argument_setting_and_variable() {
    let settings = r#"{"enableTerminalSandbox":true,"permissions":{"deny":["command(git push)"]}}"#;
    assert_eq!(
        serde_json::from_str::<Value>(settings).unwrap(),
        role_settings()
    );
    assert_eq!(
        role_argv("m", Some("high"), Some("c")),
        [
            "-p",
            "",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--log-file",
            "/dev/null",
            "--settings",
            &role_settings().to_string(),
            "--model",
            "m",
            "--effort",
            "high",
            "--conversation",
            "c",
            "--no-server",
            "--mode",
            "auto",
            "--sandbox",
        ]
    );
    let mut given = spec(ROLE_PROGRAM);
    given.env = vec![("YARD_TOKEN".into(), "t".into())];
    let command = command(&given, true);
    assert_eq!(command.get_program(), "/usr/local/bin/agy");
    assert_eq!(
        command.get_args().collect::<Vec<_>>(),
        role_argv("gemini-test", None, None)
            .iter()
            .map(std::ffi::OsStr::new)
            .collect::<Vec<_>>()
    );
    let env: Vec<_> = command.get_envs().collect();
    for (name, value) in [("AGY_CLI_DISABLE_AUTO_UPDATE", "true"), ("YARD_TOKEN", "t")] {
        assert!(
            env.contains(&(name.as_ref(), Some(value.as_ref()))),
            "{name}"
        );
    }
}

#[test]
fn a_role_starts_only_the_profiled_program_in_a_clean_home_resumes_included() {
    let dir = crate::hermetic::temp_path("agy-role");
    std::fs::create_dir_all(dir.join("home/.gemini")).unwrap();
    std::fs::create_dir_all(dir.join("work/.git")).unwrap();
    let mut given = spec("/usr/bin/agy");
    given.cwd = dir.join("work");
    given.env = vec![("HOME".into(), dir.join("home").display().to_string())];
    let error = may_start(&given).unwrap_err();
    assert!(error.contains("only as /usr/local/bin/agy"), "{error}");
    given.program = ROLE_PROGRAM.into();
    assert_eq!(may_start(&given), Ok(()));
    std::fs::write(dir.join("home/.gemini/GEMINI.md"), "").unwrap();
    given.resume = Some("kept".into());
    // Nothing is started: the check comes before the login check and the run.
    let done = attempt(&given, &Handle::default(), &SystemClock, &mut |_| {
        panic!("an event")
    });
    let error = done.error.unwrap();
    assert!(error.contains(".gemini/GEMINI.md"), "{error}");
    assert_eq!(done.session_id.as_deref(), Some("kept"));
    std::fs::remove_dir_all(dir).unwrap();
}

/// A program that prints the recorded streams, then stays.
fn replay(stdout: &str, stderr: &str) -> (crate::Outcome, bool) {
    let streams = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/streams");
    let mut command = crate::hermetic::command("sh");
    let script = r#"[ -z "$2" ] || cat "$2" >&2; cat "$1"; exec sleep 30"#;
    command
        .args(["-c", script, "sh", &format!("{streams}/{stdout}")])
        .arg(match stderr {
            "" => String::new(),
            name => format!("{streams}/{name}"),
        })
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    let (spec, handle) = (spec(ROLE_PROGRAM), Handle::default());
    let mut parser = Parser::role();
    let child = handle.spawn(&mut command).unwrap();
    let watched = process::watch(
        child,
        &mut parser,
        None,
        &spec,
        &handle,
        &SystemClock,
        &mut |_| {},
    );
    assert_eq!(watched.ended, Ended::Exited);
    (
        parser.finish(watched.clean, watched.stderr, None),
        // It stays 30 s and exits 0, so anything else is the driver's stop.
        !watched.clean && watched.code.is_none(),
    )
}

#[test]
fn the_auto_mode_warning_stops_a_role_that_would_have_succeeded() {
    let (out, killed) = replay(
        "antigravity-role-auto-off.stdout",
        "antigravity-role-auto-off.stderr",
    );
    assert!(killed);
    assert_eq!(out.is_error, Some(true));
    let error = out.error.unwrap();
    assert!(error.contains("its reviewer, is off"), "{error}");
    assert!(error.contains("apparmor"), "{error}");
}

#[test]
fn a_swarm_call_read_as_the_drain_runs_out_still_ends_the_group() {
    let pid_file = crate::hermetic::temp_path("agy-swarm-worker");
    let mut command = crate::hermetic::command("sh");
    let script = r#"sleep 30 >/dev/null 2>&1 & echo $! >"$1"
echo '{"event":"init","conversation_id":"c","init":{}}'
echo '{"event":"step_update","step_update":{"step_index":1,"state":"DONE","step_type":"tool","tool_name":"swarm"}}'"#;
    command
        .args(["-c", script, "sh"])
        .arg(&pid_file)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    let (spec, handle) = (spec(ROLE_PROGRAM), Handle::default());
    let child = handle.spawn(&mut command).unwrap();
    // A slow reader of each event: the swarm line is handled after the time
    // allowed for draining an exited program's output.
    process::watch(
        child,
        &mut Parser::role(),
        None,
        &spec,
        &handle,
        &SystemClock,
        &mut |_| std::thread::sleep(2 * process::TICK),
    );
    let worker: libc::pid_t = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    // Gone once it has been reaped, shortly after the kill.
    let gone = (0..100).any(|_| {
        std::thread::sleep(Duration::from_millis(20));
        unsafe { libc::kill(worker, 0) != 0 }
    });
    if !gone {
        unsafe { libc::kill(worker, libc::SIGKILL) };
    }
    assert!(gone, "the worker outlived the run");
}

#[test]
fn a_swarm_call_stops_a_roles_run() {
    let (out, killed) = replay("antigravity-role-swarm.stdout", "");
    assert!(killed);
    assert_eq!(out.is_error, Some(true));
    assert!(out.error.unwrap().contains("called swarm"));
}

#[test]
fn a_refused_call_that_ends_the_run_is_not_a_success() {
    let lines = include_str!("../../tests/streams/antigravity-role-refused.stdout");
    for (mut parser, says) in [
        (Parser::role(), "stopped by a refusal"),
        (Parser::new(), "awaiting permission"),
    ] {
        let events: Vec<_> = lines.lines().flat_map(|line| parser.line(line)).collect();
        assert!(events.iter().any(|event| matches!(
            event,
            Event::Tool { failed: true, result, .. } if result.contains("user denied permission")
        )));
        let out = parser.finish(true, String::new(), None);
        assert_eq!(out.is_error, Some(true));
        assert!(out.error.unwrap().contains(says));
    }
}
