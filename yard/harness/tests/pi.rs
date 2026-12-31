//! Pi streams from delegate at 06aa6f2, redacted with redact.jq. The six
//! `pi-*` recordings are real; `pi-limit` and inline error streams are
//! made by hand. No test starts Pi or a model.
use crate::{hermetic, serial};
use harness::pi::Parser;
use harness::{Driver, Handle, Sent, Spec, Usage};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

fn replay(name: &str) -> harness::Outcome {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/streams/pi-{name}.stdout"));
    let mut p = Parser::new();
    for line in std::fs::read_to_string(path).unwrap().lines() {
        p.line(line);
    }
    p.finish(true, String::new(), None)
}
fn spec(dir: &Path) -> Spec {
    Spec {
        driver: Driver::Pi,
        program: dir.join("standin").display().to_string(),
        cwd: dir.into(),
        model: "unknown/model".into(),
        effort: None,
        prompt: "hello".into(),
        env: vec![("TMPDIR".into(), dir.display().to_string())],
        resume: None,
        idle: Duration::from_secs(30),
        tool_idle: Duration::from_secs(30),
        deadline: None,
        grace: Duration::from_millis(100),
        owner_messages: vec![],
        keep_days: None,
        compact_tokens: None,
        startup: None,
        resume_same_level: false,
        status: true,
    }
}
fn setup(script: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let dir = hermetic::temp_path("pi-driver");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("standin"), script).unwrap();
    std::fs::set_permissions(dir.join("standin"), std::fs::Permissions::from_mode(0o755)).unwrap();
    dir
}
#[test]
fn recordings_start_resume_tools_and_error() {
    let first = replay("plain-answer");
    let resume = replay("resume-answer");
    assert_eq!(first.text, "391\nSTATUS: DONE");
    assert_eq!(resume.text, "392\nSTATUS: DONE");
    assert_eq!(first.session_id, resume.session_id);
    assert!(first.usage.input > 0);
    let tools = replay("tool-calls-fix");
    assert!(tools.error.is_none());
    assert_eq!(
        tools.last_turn,
        Usage {
            input: 1006,
            output: 30,
            cache_read: 4608,
            cache_write: 0
        }
    );
    assert!(
        replay("needs-context")
            .text
            .contains("STATUS: NEEDS_CONTEXT")
    );
    assert!(
        replay("error-bad-model")
            .error
            .unwrap()
            .contains("no-such-model")
    );
    assert!(replay("cancelled").error.is_some());
}
#[test]
fn hand_made_errors_and_unreadable_output_cannot_succeed() {
    for (line, expected) in [
        ("not json", "unreadable"),
        (r#"{"type":"new_unknown_event"}"#, "unreadable"),
        (
            r#"{"type":"agent_end","messages":[{"role":"assistant","stopReason":"error","errorMessage":"openai API error (503): unavailable"}]}"#,
            "503",
        ),
        (
            r#"{"type":"agent_end","messages":[{"role":"assistant","stopReason":"error","errorMessage":"No API key found: login required"}]}"#,
            "login",
        ),
        (
            r#"{"type":"agent_end","messages":[{"role":"assistant"}]}"#,
            "stopReason",
        ),
    ] {
        let mut p = Parser::new();
        p.line(line);
        let out = p.finish(true, String::new(), None);
        assert!(out.error.unwrap().contains(expected));
        assert_eq!(out.is_error, Some(true));
    }
    assert!(replay("limit").limit);
    assert!(
        harness::pricing::cost(
            "openai/gpt-6-luna",
            &harness::Usage {
                input: 1,
                ..Default::default()
            }
        )
        .is_some()
    );
    assert!(
        harness::pricing::cost(
            "unknown/model",
            &harness::Usage {
                input: 1,
                ..Default::default()
            }
        )
        .is_none()
    );
    assert!(
        Parser::new()
            .finish(true, String::new(), None)
            .error
            .is_some()
    );
}
#[test]
fn stand_in_starts_resumes_and_unknown_price_stays_unknown() {
    let _guard = serial();
    let dir = setup(
        "#!/bin/sh\nif [ \"$1\" = --version ]; then echo stub; exit; fi\nprintf '%s\\n' \"$@\" > argv\nprintf '%s' \"$TMPDIR\" > tmpdir\ncat > prompt\ncat stream\n",
    );
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/streams/pi-plain-answer.stdout"),
        dir.join("stream"),
    )
    .unwrap();
    let mut s = spec(&dir);
    s.resume = Some("resume-id".into());
    let out = harness::run(&s, &Handle::default(), &mut |_| {});
    assert_eq!(out.status, "DONE");
    assert_eq!(out.cost_usd, None);
    assert!(
        std::fs::read_to_string(dir.join("argv"))
            .unwrap()
            .contains("--session-id\nresume-id\n")
    );
    assert!(
        std::fs::read_to_string(dir.join("prompt"))
            .unwrap()
            .contains("hello")
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("tmpdir")).unwrap(),
        dir.join(".yard-pi-resume-id").display().to_string()
    );
    std::fs::remove_dir(dir.join(".yard-pi-resume-id")).unwrap();
    std::os::unix::fs::symlink(&dir, dir.join(".yard-pi-resume-id")).unwrap();
    let refused = harness::run(&s, &Handle::default(), &mut |_| {});
    assert!(refused.last.error.unwrap().contains("not private"));
    s.resume = None;
    let out = harness::run(&s, &Handle::default(), &mut |_| {});
    assert_eq!(out.status, "DONE");
    assert!(
        std::fs::read_to_string(dir.join("argv"))
            .unwrap()
            .contains("--session-id\n")
    );
    std::fs::remove_dir_all(dir).unwrap();
}
#[test]
fn missing_program_and_login_are_failures() {
    let _guard = serial();
    let dir = setup("#!/bin/sh\necho 'No API key found: login required' >&2\nexit 1\n");
    let mut s = spec(&dir);
    let out = harness::run(&s, &Handle::default(), &mut |_| {});
    assert!(out.last.error.unwrap().contains("login"));
    s.program = "pi-not-present".into();
    s.env.push(("PATH".into(), dir.display().to_string()));
    let out = harness::run(&s, &Handle::default(), &mut |_| {});
    assert!(out.last.error.unwrap().contains("pi-not-present"));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn unreadable_bytes_after_a_result_are_not_success() {
    let _guard = serial();
    let dir = setup(
        "#!/bin/sh\nif [ \"$1\" = --version ]; then echo stub; exit; fi\ncat stream\nprintf '\\377\\n'\n",
    );
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/streams/pi-plain-answer.stdout"),
        dir.join("stream"),
    )
    .unwrap();
    let out = harness::run(&spec(&dir), &Handle::default(), &mut |_| {});
    assert_eq!(out.status, "ERROR");
    assert!(out.last.error.unwrap().contains("unreadable"));
    std::fs::remove_dir_all(dir).unwrap();
}

fn wait_for(path: &Path) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !path.exists() {
        assert!(Instant::now() < deadline, "stand-in did not become ready");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn held_message_is_given_next_turn_and_stop_ends_process() {
    let _guard = serial();
    let dir = setup(
        "#!/bin/sh\nif [ \"$1\" = --version ]; then echo stub; exit; fi\nn=1; [ -f count ] && n=2; echo $n > count\ncat > \"prompt$n\"\necho '{\"type\":\"session\",\"id\":\"session-1\"}'\nif [ $n = 1 ]; then\n  touch ready\n  if [ -f stop ]; then exec sleep 600; fi\n  while [ ! -f go ]; do sleep 0.02; done\nfi\necho '{\"type\":\"message_end\",\"message\":{\"role\":\"assistant\",\"model\":\"x\",\"usage\":{\"input\":1},\"content\":[{\"type\":\"text\",\"text\":\"STATUS: DONE\"}]}}'\necho '{\"type\":\"agent_end\",\"messages\":[{\"role\":\"assistant\",\"stopReason\":\"stop\",\"content\":[{\"type\":\"text\",\"text\":\"STATUS: DONE\"}]}]}'\n",
    );
    let s = spec(&dir);
    let h = Handle::default();
    let h2 = h.clone();
    let join = std::thread::spawn(move || harness::run(&s, &h2, &mut |_| {}));
    wait_for(&dir.join("ready"));
    assert_eq!(h.send("held message"), Sent::Held);
    std::fs::write(dir.join("go"), "").unwrap();
    assert_eq!(join.join().unwrap().status, "DONE");
    assert!(
        std::fs::read_to_string(dir.join("prompt2"))
            .unwrap()
            .contains("held message")
    );
    std::fs::remove_file(dir.join("ready")).unwrap();
    std::fs::remove_file(dir.join("count")).unwrap();
    std::fs::write(dir.join("stop"), "").unwrap();
    let s = spec(&dir);
    let h = Handle::default();
    let h2 = h.clone();
    let join = std::thread::spawn(move || harness::run(&s, &h2, &mut |_| {}));
    wait_for(&dir.join("ready"));
    h.stop();
    assert_eq!(join.join().unwrap().last.ended, harness::Ended::Stopped);
    std::fs::remove_dir_all(dir).unwrap();
}
