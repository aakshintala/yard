//! An activation on Claude launches with the owner's auto-mode rules and the
//! authority file as its `--settings` file (t-1207): the file is written in
//! the job's directory and is the one `--settings` of the launch, with the
//! retention setting merged in. A lane job and a helper never get it.

use super::*;
use crate::ports::job_runner::builtin::SETTINGS;

/// Settings as `config::auto_mode::settings` builds them, for a rules file
/// with one entry of each list and an authority file ending in `tail`.
fn built(tail: &str) -> String {
    let lead = crate::config::auto_mode::AUTHORITY_LEAD;
    serde_json::json!({"autoMode": {
        "environment": ["RULES-ENV-1207", format!("{lead}\n\n## Kept for the owner\n\n{tail}")],
        "allow": ["RULES-ALLOW-1207"],
    }})
    .to_string()
}

/// An activation spec of `kind` whose job carries `settings`.
fn activation(setup: &Setup, kind: JobKind, settings: Option<String>) -> JobSpec {
    JobSpec {
        models: None,
        kind,
        brief: "## Subject\n\nTicket t-5 parked.\n".to_string(),
        activation: Some(crate::ports::job_runner::ActivationJob {
            warm_up: false,
            command_output_max_chars: None,
            outputs: None,
            id: 9,
            model: "example/role".to_string(),
            timeout_ms: 60_000,
            token: match kind {
                JobKind::Helper => String::new(),
                _ => "role-token-for-9".to_string(),
            },
            compact_window_tokens: 0,
            prompt_cache: None,
            role_tools: None,
            auto_mode_settings: settings,
            owner_messages: Vec::new(),
        }),
        ..setup.spec(kind)
    }
}

/// The job's settings file, read as JSON, and the launch's argv.
fn launched(setup: &Setup, key: &str, n: usize) -> (Value, String) {
    let file = setup.job_dir(key).join(SETTINGS);
    let argv = fs::read_to_string(setup.bin(&format!("claude-{n}.argv"))).unwrap();
    let at = format!("--settings\n{}\n", file.display());
    assert!(argv.contains(&at), "{argv}");
    assert_eq!(argv.matches("--settings\n").count(), 1, "{argv}");
    let settings = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
    (settings, argv)
}

#[test]
fn an_activation_launches_with_the_rules_and_the_authority_file_as_its_settings() {
    let setup = Setup::new("auto-mode-activation");
    let runner = setup.runner();
    setup.record("DONE", "Settled.");
    let text = built("- Credentials.\n");
    let mut spec = activation(&setup, JobKind::Activation, Some(text.clone()));
    spec.activation.as_mut().unwrap().role_tools = Some(vec!["Bash".into()]);
    let job = runner.start("t-0-activation-1-9", &spec).unwrap();
    runner.wait_for(&job, wait::bound()).unwrap();
    let (settings, argv) = launched(&setup, "t-0-activation-1-9", 1);
    assert!(argv.contains("--tools\nBash\n"), "{argv}");
    let expected: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(settings, expected);
    // A resume keeps its system prompt, and is given its settings again.
    let next = runner
        .resume("t-0-activation-2-9", &job, &spec, "What changed.")
        .unwrap();
    runner.wait_for(&next, wait::bound()).unwrap();
    let (settings, argv) = launched(&setup, "t-0-activation-2-9", 2);
    assert!(argv.contains("--resume\n"), "{argv}");
    assert!(argv.contains("--tools\nBash\n"), "{argv}");
    assert_eq!(settings, expected);
}

/// A cache warm-up's settings file, as the harness is given it, refuses a
/// tool call (t-2267): every hook for it exits 2, which blocks the call.
#[test]
fn a_cache_warm_up_is_delivered_a_hook_that_blocks_every_tool() {
    let setup = Setup::new("auto-mode-warm-up");
    let runner = setup.runner();
    setup.record("DONE", "OK.");
    let text = crate::activations::deny_every_tool(&built("- Credentials.\n")).unwrap();
    let mut spec = activation(&setup, JobKind::Activation, Some(text));
    let job = spec.activation.as_mut().unwrap();
    (job.warm_up, job.token) = (true, String::new());
    job.role_tools = Some(vec!["Bash".into()]);
    let job = runner.start("t-0-activation-1-9", &spec).unwrap();
    runner.wait_for(&job, wait::bound()).unwrap();
    let (settings, _) = launched(&setup, "t-0-activation-1-9", 1);
    let entries = settings["hooks"]["PreToolUse"].as_array().unwrap();
    assert_eq!(entries[0]["matcher"], "*");
    let blocked = entries[0]["hooks"].as_array().unwrap().iter().any(|hook| {
        let status = std::process::Command::new("sh")
            .args(["-c", hook["command"].as_str().unwrap()])
            .status()
            .unwrap();
        status.code() == Some(2)
    });
    // What Claude Code does with a call: it runs it unless a hook blocked it.
    let ran = setup.bin("tool-ran");
    if !blocked {
        fs::write(&ran, "").unwrap();
    }
    assert!(blocked && !ran.exists());
}

/// Claude Code takes the last `--settings` only (checked against 2.1.347:
/// two files, the second's keys alone are in force), so an activation that
/// keeps its session gets one file holding both.
#[test]
fn the_settings_file_holds_the_retention_setting_beside_the_rules() {
    let setup = Setup::new("auto-mode-keep");
    let runner = setup.runner();
    setup.record("DONE", "Settled.");
    let text = built("- Credentials.\n");
    let spec = activation(&setup, JobKind::Activation, Some(text));
    let mut order = runner.prepare(&spec).unwrap();
    order.session_keep_days = Some(60);
    let job = runner.launch("t-0-activation-1-9", &order).unwrap();
    runner.wait_for(&job, wait::bound()).unwrap();
    let (settings, argv) = launched(&setup, "t-0-activation-1-9", 1);
    assert_eq!(settings["cleanupPeriodDays"], 60);
    assert_eq!(settings["autoMode"]["allow"][0], "RULES-ALLOW-1207");
    assert!(!argv.contains("cleanupPeriodDays"), "{argv}");
}

#[test]
fn a_lane_job_and_a_helper_launch_without_the_rules() {
    let setup = Setup::new("auto-mode-none");
    let runner = setup.runner();
    setup.record("DONE", "Done.");
    // A lane's build, its session kept: only the retention setting.
    let mut build = setup.spec(JobKind::Build);
    build.lane.restore = Some("## Ticket t-3".to_string());
    let helper = activation(&setup, JobKind::Helper, None);
    for (n, (key, spec)) in [("t-3-build-1-1", build), ("t-0-helper-1-9", helper)]
        .into_iter()
        .enumerate()
    {
        let order = runner.prepare(&spec).unwrap();
        assert_eq!(order.auto_mode_settings, None);
        let job = runner.launch(key, &order).unwrap();
        runner.wait_for(&job, wait::bound()).unwrap();
        let argv = fs::read_to_string(setup.bin(&format!("claude-{}.argv", n + 1))).unwrap();
        assert!(!argv.contains(SETTINGS), "{argv}");
        assert!(!argv.contains("autoMode"), "{argv}");
        assert!(!setup.job_dir(key).join(SETTINGS).exists());
    }
}

/// The installed Claude Code reads the file the job was launched with: its
/// `auto-mode config` holds the rules and the authority file whole, a
/// keep-list item from the file's end included. Whether that item decides
/// the reviewer's verdict needs a live model call, which no test makes;
/// this checks the entry reaches the reviewer's config uncut.
#[test]
#[ignore = "runs the installed claude CLI: cargo test auto_mode -- --ignored"]
fn the_installed_cli_reads_the_rules_and_the_whole_authority_file_from_the_settings() {
    let setup = Setup::new("auto-mode-cli");
    let runner = setup.runner();
    setup.record("DONE", "Settled.");
    // A draft about as long as the owner's, its keep list last.
    let filler = "- A rule of how the roles decide as a team, at length.\n".repeat(100);
    let tail = format!("{filler}\n## Kept for the owner\n\n- Rotating the deploy key KEEP-1207.\n");
    let text = built(&tail);
    let order = runner
        .prepare(&activation(&setup, JobKind::Activation, Some(text)))
        .unwrap();
    let job = runner.launch("t-0-activation-1-9", &order).unwrap();
    runner.wait_for(&job, wait::bound()).unwrap();
    let file = setup.job_dir("t-0-activation-1-9").join(SETTINGS);
    let out = crate::testing::command("claude")
        .env("PATH", crate::testing::path_with(&["claude"]))
        .arg("--settings")
        .arg(&file)
        .args(["auto-mode", "config"])
        .current_dir(&setup.root)
        .output()
        .expect("claude is installed");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let config: Value = serde_json::from_slice(&out.stdout).unwrap();
    let environment = config["environment"].as_array().unwrap();
    assert!(
        environment.iter().any(|entry| entry == "RULES-ENV-1207"),
        "{config}"
    );
    let allow = config["allow"].as_array().unwrap();
    assert!(
        allow.iter().any(|entry| entry == "RULES-ALLOW-1207"),
        "{config}"
    );
    let lead = crate::config::auto_mode::AUTHORITY_LEAD;
    let authority = environment
        .iter()
        .filter_map(Value::as_str)
        .find(|entry| entry.starts_with(lead))
        .expect("the authority entry");
    assert!(authority.len() > 5000, "{}", authority.len());
    assert!(
        authority.ends_with("- Rotating the deploy key KEEP-1207.\n"),
        "{authority}"
    );
}
