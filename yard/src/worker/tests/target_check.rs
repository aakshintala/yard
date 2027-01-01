//! A target account's runner running a tool's activation check: once per
//! attempt, whatever happens to the link or to the runner meanwhile (t-3255).

use std::fs;
use std::os::unix::fs::PermissionsExt;

use super::role::{Client, Serving, own_uid, role_config};
use super::*;
use crate::worker::protocol::RelayRoute;

/// A target runner's config whose check runs `script`, with claude 1.0 as
/// its tool. The check is told its folder as `$DIR`'s stand-in `{dir}`.
fn target(dir: &Path, script: Option<&str>) -> WorkerConfig {
    let program = dir.join("claude");
    fs::write(&program, "#!/bin/sh\necho 1.0\n").unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    let mut config = role_config(dir, own_uid());
    let script = script.map(|script| script.replace("{dir}", &dir.display().to_string()));
    config.role.as_mut().unwrap().target = Some(runner::TargetAccount {
        name: "alpha".into(),
        account: "yard-role-alpha".into(),
        home: dir.to_path_buf(),
        policy: dir.join("policy"),
        protected: vec![dir.join("owner")],
        activation_check: script.map_or(Vec::new(), |script| {
            vec!["/bin/sh".into(), "-c".into(), script]
        }),
        policy_owner: None,
    });
    config
}

/// What the runner says of attempt `run`, asked on a connection of its own.
fn ask(config: &WorkerConfig, run: &str) -> serde_json::Value {
    let program = config.state.parent().unwrap().join("claude");
    let check = Message::ToolCheck {
        id: 0,
        harness: "claude".into(),
        program: program.display().to_string(),
        version: "1.0".into(),
        run: run.into(),
    };
    role_call(config, check)
}

/// What the runner answers `call`, made for role alpha.
fn role_call(config: &WorkerConfig, call: Message) -> serde_json::Value {
    let route = RelayRoute {
        role: "alpha".into(),
        activation: 1,
        key: "t-0-activation-1-1".into(),
        host: "second".into(),
        generation: 1,
        uid: own_uid(),
        account: "yard-role-alpha".into(),
        runner: config.runner.display().to_string(),
        mapping_revision: "mapping-1".into(),
    };
    let call = Message::RoleCall {
        id: 1,
        route: Box::new(route),
        call: Box::new(call),
    };
    Client::connect(config).ok(1, call)
}

/// Ask until attempt `run` is over.
fn outcome(config: &WorkerConfig, run: &str) -> serde_json::Value {
    let mut said = ask(config, run);
    wait::wait_until("the check to end", || {
        said = ask(config, run);
        said["state"] == "ended"
    });
    said
}

#[test]
fn an_attempt_runs_once_across_asks_lost_links_and_a_runner_restart() {
    let dir = temp_dir("target-check");
    // Each run notes what it was given, then waits for the test.
    let config = target(
        &dir,
        Some(
            "echo \"$0 $1 $2 $HOME ${USER-none}\" >> {dir}/runs; \
             while [ ! -e {dir}/go ]; do sleep 0.05; done; echo report",
        ),
    );
    let runs = || fs::read_to_string(dir.join("runs")).unwrap_or_default();
    let serving = Serving::start(&config);
    let running = serde_json::json!({"state": "running"});
    assert_eq!(ask(&config, "one"), running);
    assert_eq!(ask(&config, "one"), running);
    wait::wait_until("the check to start", || !runs().is_empty());
    serving.stop();

    let serving = Serving::start(&config);
    assert_eq!(ask(&config, "one"), running);
    // Another attempt waits for the one that still runs.
    assert_eq!(ask(&config, "two"), running);
    fs::write(dir.join("go"), "").unwrap();
    let ended = serde_json::json!({"state": "ended", "failure": null, "report": "report\n"});
    assert_eq!(outcome(&config, "one"), ended);
    assert_eq!(ask(&config, "one"), ended);
    let home = dir.display();
    let first = format!("claude --program {home}/claude {home} none\n");
    assert_eq!(runs(), first);

    // A new name is a new attempt.
    assert_eq!(outcome(&config, "two"), ended);
    assert_eq!(runs(), first.repeat(2));
    serving.stop();
}

/// The one sign-in of the machine reaches Claude Code's own status command and
/// the activation check, as the file holds it when each starts.
#[test]
fn the_kept_claude_sign_in_passes_the_tools_sign_in_check_and_no_other_name_does() {
    let dir = temp_dir("target-sign-in");
    let config = target(&dir, Some("env > {dir}/check.env; echo report"));
    // Signed in only when the token is there; what it was given is kept.
    let program = dir.join("claude");
    fs::write(
        &program,
        format!(
            "#!/bin/sh\n[ \"$1\" = --version ] && {{ echo 1.0; exit; }}\n\
             env > {}/status.env\n[ -n \"$CLAUDE_CODE_OAUTH_TOKEN\" ]\n",
            dir.display()
        ),
    )
    .unwrap();
    let serving = Serving::start(&config);
    let tool = || {
        let call = Message::Tool {
            id: 0,
            harness: "claude".into(),
            program: program.display().to_string(),
            models: Vec::new(),
        };
        role_call(&config, call)
    };
    assert_eq!(tool()["signed_in"], false);

    let file = dir.join(".config/yard/harness.env");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    for (run, token, made) in [
        ("one", "example-first", "2026-12-01"),
        ("two", "example-second", "2027-01-01"),
    ] {
        let text = format!(
            "OTHER_NAME=not-passed\nCLAUDE_CODE_OAUTH_TOKEN={token}\n\
             YARD_CLAUDE_SIGN_IN_MADE={made}\n"
        );
        fs::write(&file, text).unwrap();
        let report = tool();
        assert_eq!(report["signed_in"], true);
        assert_eq!(report["sign_in_made"], made);
        assert!(!report.to_string().contains(token));
        assert_eq!(outcome(&config, run)["state"], "ended");
        for seen in ["status.env", "check.env"] {
            let seen = fs::read_to_string(dir.join(seen)).unwrap();
            let line = format!("CLAUDE_CODE_OAUTH_TOKEN={token}");
            assert!(seen.lines().any(|at| at == line), "{seen}");
            assert!(!seen.contains("OTHER_NAME"), "{seen}");
            assert!(!seen.contains("YARD_CLAUDE_SIGN_IN_MADE"), "{seen}");
        }
    }
    serving.stop();
}

#[test]
fn a_check_past_its_time_limit_is_killed_and_its_report_dropped() {
    let dir = temp_dir("target-check-late");
    let config = target(
        &dir,
        Some("echo report; echo $$ > {dir}/pid; exec sleep 60"),
    );
    let serving = Serving::start(&config);
    ask(&config, "one");
    let pid = dir.join("pid");
    wait::wait_until("the check to start", || {
        fs::read_to_string(&pid).is_ok_and(|pid| pid.ends_with('\n'))
    });
    // As if it had started over an hour ago.
    let file = config.state.join("tool-check/claude.run");
    let mut run: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
    run["started_ms"] = (run["started_ms"].as_i64().unwrap() - 3_600_000).into();
    fs::write(&file, run.to_string()).unwrap();

    assert_eq!(
        outcome(&config, "one"),
        serde_json::json!({"state": "ended", "failure": "the check timed out", "report": null})
    );
    let pid: libc::pid_t = fs::read_to_string(&pid).unwrap().trim().parse().unwrap();
    // SAFETY: signal 0 only asks whether the process is there.
    wait::wait_until(
        "the check to be gone",
        || unsafe { libc::kill(pid, 0) } != 0,
    );
    serving.stop();
}

#[test]
fn a_runner_with_no_check_configured_says_so() {
    let dir = temp_dir("target-check-unset");
    let config = target(&dir, None);
    let serving = Serving::start(&config);
    assert_eq!(ask(&config, "one"), serde_json::json!({"state": "unset"}));
    serving.stop();
}
