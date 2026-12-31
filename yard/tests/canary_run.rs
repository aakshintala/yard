//! `yard canary-run`, by which a release candidate's own `yard` runs the
//! canary's task (`eval/canary.py --program-dir`).

use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::process::{Output, Stdio};

use crate::hermetic;

fn canary_run(args: &[&str], input: &str) -> Output {
    let mut child = hermetic::command(env!("CARGO_BIN_EXE_yard"))
        .arg("canary-run")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // A refused argument reads no input, so the pipe may be closed.
    let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
    child.wait_with_output().unwrap()
}

/// The release check would call a tool this build drives "no driver", or
/// take a request it can't read for a session's failure.
#[test]
fn it_names_its_drivers_runs_a_request_and_refuses_bad_input() {
    let named = canary_run(&["--drivers"], "");
    assert_eq!(named.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&named.stdout),
        "claude\nfiber\ngrok\nantigravity\npi\n"
    );

    let dir = hermetic::TempDir::new("canary-run", "session");
    let program = dir.path().join("fake-claude");
    std::fs::write(
        &program,
        "#!/bin/sh\n[ \"$1\" = --version ] && echo 9.9.9\nexit 3\n",
    )
    .unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let request = serde_json::json!({
        "driver": "claude", "program": program, "model": "claude-haiku-5-5",
        "cwd": dir.path(), "prompt": "write solution.py",
        "max_turns": 10, "max_tokens": 1000, "deadline_secs": 30,
    });
    let ran = canary_run(&[], &request.to_string());
    assert_eq!(ran.status.code(), Some(0));
    let result: serde_json::Value = serde_json::from_slice(&ran.stdout).unwrap();
    assert_eq!(
        (&result["ended"], &result["exit_code"]),
        (&"exited".into(), &3.into()),
        "{result}"
    );

    for (args, input) in [(&[][..], "{}"), (&["--driver"][..], "")] {
        let refused = canary_run(args, input);
        assert_eq!(refused.status.code(), Some(2));
        assert!(refused.stdout.is_empty());
    }
}
