//! The built-in harness layer: refused harnesses, the supervisor's hold on
//! a session, its events, usage and stops.

use super::*;

/// A host that refuses a harness starts no job on it, and its pick passes
/// the harness's entries over.
#[test]
fn a_refused_harness_runs_no_job() {
    {
        let setup = Setup::new("refused");
        let runner = LiveJobRunner::new(setup.harnessed(&["claude"]));
        let spec = setup.spec(JobKind::Build);
        let pick = runner.pick(&spec).unwrap();
        assert_eq!(pick.chosen, None);
        assert_eq!(
            pick.skipped,
            vec![(
                "example/builder".to_string(),
                "this host refuses harness claude".to_string()
            )]
        );
        let error = runner.start("t-3-build-1-1", &spec).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("this host refuses harness claude"),
            "{error}"
        );
        assert_eq!(setup.runs(), 0);

        // An order prepared where nothing is refused is refused at launch.
        let order = LiveJobRunner::new(setup.harnessed(&[]))
            .prepare(&spec)
            .unwrap();
        assert_eq!(order.harness.as_ref().unwrap().name, "claude");
        let error = runner.launch("t-3-build-1-2", &order).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("this host refuses harness claude"),
            "{error}"
        );
        assert!(!setup.job_dir("t-3-build-1-2").exists());
        assert_eq!(setup.runs(), 0);
    }
}

/// Refusing another harness leaves this one's jobs alone, and a check
/// never has a harness to refuse.
#[test]
fn a_host_refusing_another_harness_runs_this_one() {
    let setup = Setup::new("other");
    setup.record("DONE", "built");
    let runner = LiveJobRunner::new(setup.harnessed(&["codex"]));
    let job = runner
        .start("t-3-build-1-1", &setup.spec(JobKind::Build))
        .unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    assert_eq!(setup.runs(), 1);
}

/// `yard supervise` holds the harness itself, and the job dir gets the
/// session, the events and the record.
#[test]
fn a_builtin_job_is_held_by_the_supervisor() {
    let setup = Setup::new("builtin");
    fs::write(setup.bin("claude.stdout"), recorded("clean-end.stdout")).unwrap();
    let runner = LiveJobRunner::new(setup.harnessed(&[]));
    let key = "t-3-build-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    assert_eq!(setup.runs(), 1);

    let env = fs::read_to_string(setup.bin("claude-1.env")).unwrap();
    assert_eq!(env, format!("{key} {key}"));
    let argv = fs::read_to_string(setup.bin("claude-1.argv")).unwrap();
    assert!(argv.contains("--model\nexample/builder\n"), "{argv}");
    assert!(!argv.contains("--effort"), "{argv}");
    let stdin = fs::read_to_string(setup.bin("claude-1.stdin")).unwrap();
    assert!(stdin.contains("STATUS: NEEDS_CONTEXT."), "{stdin}");

    let dir = setup.job_dir(key);
    let session = "4aa8b2ac-3012-4e9c-aa62-f2bdd8cde647";
    assert_eq!(fs::read_to_string(dir.join("session")).unwrap(), session);
    let events = fs::read_to_string(dir.join("events.jsonl")).unwrap();
    let kinds: Vec<String> = events
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap()["kind"].to_string())
        .collect();
    assert_eq!(
        kinds,
        [
            "\"told\"",
            "\"call1_usage\"",
            "\"usage\"",
            "\"tool\"",
            "\"said\"",
            "\"usage\"",
            "\"end\""
        ]
    );
    let lines: Vec<serde_json::Value> = events
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert!(
        lines[0]["text"]
            .as_str()
            .unwrap()
            .contains("STATUS: NEEDS_CONTEXT.")
    );
    assert_eq!(lines[3]["name"], "Bash");
    assert_eq!(lines[3]["result"], "hello-yard");
    assert_eq!(lines[4]["text"], "hello-yard\n\nSTATUS: DONE");
    assert_eq!(lines[6]["status"], "DONE");

    let result = runner.result(&job).unwrap();
    assert_eq!(result.tokens, Some(100));
    assert_eq!(
        result.usage,
        Usage {
            input_tokens: Some(4),
            output_tokens: Some(96),
            cache_read_tokens: Some(37_766),
            cache_write_tokens: Some(20_197),
            cost_usd: Some(0.00446546),
            cost_estimated: Some(false),
            session_id: Some(session.to_string()),
            harness: Some("claude".to_string()),
            harness_version: Some("2.1.337".to_string()),
            model_reported: Some("claude-haiku-5-5".to_string()),
            retries: Some(0),
            sends_refused: Some(0),
            // No compaction; the last turn's input, cache read and write.
            compactions: Some(0),
            last_context: Some(30_094),
            owner_unread: Some(0),
            ..Usage::default()
        }
    );
    assert!(runner.can_resume(&job));

    // The resume continues the session and counts only its own turns.
    fs::write(setup.bin("claude.stdout"), recorded("resumed.stdout")).unwrap();
    let next = runner
        .resume("t-3-build-1-2", &job, &setup.spec(JobKind::Build), "go on")
        .unwrap();
    assert_eq!(
        runner.wait_for(&next, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    let argv = fs::read_to_string(setup.bin("claude-2.argv")).unwrap();
    assert!(argv.contains(&format!("--resume\n{session}\n")), "{argv}");
    let usage = runner.result(&next).unwrap().usage;
    assert_eq!(
        (usage.input_tokens, usage.output_tokens, usage.cost_usd),
        (Some(2), Some(16), Some(0.00043372))
    );
}

/// The idle watchdog kills a harness that went quiet after its closing text
/// began, and the job fails with the note the conductor reads: a handoff
/// recorded before the kill is what then decides the job
/// (`tests/job_end/`, which scripts this very note).
#[test]
fn the_idle_watchdog_kills_a_quiet_harness_and_ends_the_job_failed_with_its_note() {
    let setup = Setup::new("idle-watchdog");
    let line = |value: serde_json::Value| value.to_string() + "\n";
    let mut stream = line(serde_json::json!({"type": "system", "subtype": "init",
        "session_id": "s-1", "model": "m", "claude_code_version": "1"}));
    stream += &line(
        serde_json::json!({"type": "assistant", "message": {"id": "m1",
        "content": [{"type": "text", "text": "Writing my closing text."}]}}),
    );
    fs::write(setup.bin("claude.stdout"), stream).unwrap();
    // The stand-in then holds, writing nothing, until it is killed.
    fs::write(setup.bin("claude.hold"), "").unwrap();
    let mut config = setup.harnessed(&[]);
    config.harness.idle_secs = 1;
    let runner = LiveJobRunner::new(config);
    let key = "t-3-build-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Failed)
    );
    let stderr = fs::read_to_string(setup.job_dir(key).join("stderr")).unwrap();
    assert!(
        stderr.contains("yard: the harness gave no output for 1 s and was stopped"),
        "{stderr}"
    );
}

/// The persisted stop and stderr agree on the last observed in-flight work.
#[test]
fn an_idle_stop_records_what_was_in_flight() {
    let setup = Setup::new("idle-in-flight");
    let stream = serde_json::json!({"type": "assistant", "session_id": "s-1",
        "message": {"id": "m1", "content": [{"type": "text", "text": "Working."}]}});
    fs::write(setup.bin("claude.stdout"), format!("{stream}\n")).unwrap();
    fs::write(setup.bin("claude.hold"), "").unwrap();
    let mut config = setup.harnessed(&[]);
    config.harness.idle_secs = 1;
    let runner = LiveJobRunner::new(config);
    let key = "t-3-build-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Failed)
    );
    let dir = setup.job_dir(key);
    let stderr = fs::read_to_string(dir.join("stderr")).unwrap();
    assert!(stderr.contains("In flight: a model request."), "{stderr}");
    let record: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("record.json")).unwrap()).unwrap();
    assert_eq!(record["yard"]["inFlight"]["kind"], "model_request");
}

/// parks.md section 1: a harness process killed with no result line, while
/// its supervisor survives, is a cut job. One that exits clean with no
/// result line, and one that reported an error, are not.
#[test]
fn a_killed_harness_is_a_cut_job_and_a_reported_error_is_not() {
    let cut_of = |name: &str, stdout: &str, stderr: &str, exit: &str| {
        let setup = Setup::new(name);
        fs::write(setup.bin("claude.stdout"), stdout).unwrap();
        fs::write(setup.bin("claude.stderr"), stderr).unwrap();
        fs::write(setup.bin("claude.exit"), exit).unwrap();
        let runner = LiveJobRunner::new(setup.harnessed(&[]));
        let job = runner
            .start("t-3-build-1-1", &setup.spec(JobKind::Build))
            .unwrap();
        assert_eq!(
            runner.wait_for(&job, wait::bound()).unwrap(),
            Some(JobState::Failed)
        );
        runner.result(&job).unwrap().cut
    };
    assert!(cut_of("cut-killed", "not a stream line\n", "", "137"));
    assert!(!cut_of("cut-clean", "not a stream line\n", "", "0"));
    assert!(!cut_of(
        "cut-error",
        &recorded("harness-error.stdout"),
        &recorded("harness-error.stderr"),
        "1"
    ));
}

/// The harness's own error message is kept in `stderr` and nowhere else
/// in the job dir.
#[test]
fn a_harness_error_is_kept_to_stderr() {
    let setup = Setup::new("harness-error");
    fs::write(setup.bin("claude.stdout"), recorded("harness-error.stdout")).unwrap();
    fs::write(setup.bin("claude.stderr"), recorded("harness-error.stderr")).unwrap();
    fs::write(setup.bin("claude.exit"), "1").unwrap();
    let runner = LiveJobRunner::new(setup.harnessed(&[]));
    let key = "t-3-build-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
    let error = "There's an issue with the selected model";
    let dir = setup.job_dir(key);
    let mut seen = Vec::new();
    for entry in fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        if text.contains(error) {
            seen.push(path.file_name().unwrap().to_string_lossy().into_owned());
        }
    }
    // The session log's `end` holds it too, with its secrets removed.
    seen.sort();
    assert_eq!(seen, ["events.jsonl", "stderr"]);
    let events = fs::read_to_string(dir.join("events.jsonl")).unwrap();
    let end: serde_json::Value = serde_json::from_str(events.lines().last().unwrap()).unwrap();
    assert_eq!(end["kind"], "end");
    assert!(end["text"].as_str().unwrap().contains(error), "{end}");
    let result = runner.result(&job).unwrap();
    assert!(!format!("{result:?}").contains(error));
    // t-1094: a harness that exited unclean is failed with its exit code.
    assert_eq!(result.usage.failure.as_deref(), Some("exit 1"));
}

/// t-1094: how a builtin job's harness ended is the job's failure: a kill
/// with no result is a cut, a clean exit with no result the harness's
/// error, and a clean end has none.
#[test]
fn a_builtin_jobs_failure_names_how_its_harness_ended() {
    let failure_of = |name: &str, stdout: &str, exit: &str| {
        let setup = Setup::new(name);
        fs::write(setup.bin("claude.stdout"), stdout).unwrap();
        fs::write(setup.bin("claude.exit"), exit).unwrap();
        let runner = LiveJobRunner::new(setup.harnessed(&[]));
        let job = runner
            .start("t-3-build-1-1", &setup.spec(JobKind::Build))
            .unwrap();
        runner.wait_for(&job, wait::bound()).unwrap();
        runner.result(&job).unwrap().usage.failure
    };
    assert_eq!(
        failure_of("failure-killed", "not a stream line\n", "137").as_deref(),
        Some("cut")
    );
    // A clean exit with no result line is the harness's own error.
    assert_eq!(
        failure_of("failure-no-result", "not a stream line\n", "0").as_deref(),
        Some("harness error")
    );
    assert_eq!(
        failure_of("failure-clean", &recorded("clean-end.stdout"), "0"),
        None
    );
}

/// The supervisor removes secrets before it writes an event: the lane's
/// token and a GitHub token placed in a tool's input, a tool's result and
/// the model's text are in no file of the job dir, each left a marker and is
/// counted, and the home directory is `~` and counted as nothing.
#[test]
fn a_builtin_jobs_events_are_written_with_secrets_removed() {
    let setup = Setup::new("removed");
    let lane = format!("lane-{}", "q7".repeat(16));
    let github = format!("ghp_{}", "Zx9Yw8".repeat(7));
    // The supervisor removes the home its own environment names: the order
    // gives it this one, not the host's.
    let home = crate::testing::temp_path("removed-home")
        .display()
        .to_string();
    let line = |value: serde_json::Value| value.to_string() + "\n";
    let mut stream = String::new();
    stream += &line(serde_json::json!({"type": "system", "subtype": "init",
        "session_id": "s-1", "model": "m", "claude_code_version": "1"}));
    stream += &line(
        serde_json::json!({"type": "assistant", "message": {"id": "m1",
        "content": [{"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command":
            format!("curl -H 'Authorization: Bearer {lane}' {home}/a {home}/b")}}]}}),
    );
    stream += &line(serde_json::json!({"type": "user", "message": {"content": [
        {"type": "tool_result", "tool_use_id": "t1", "is_error": false,
         "content": format!("{home}/c\n{github}\n{home}/d {home}/e")}]}}));
    stream += &line(
        serde_json::json!({"type": "assistant", "message": {"id": "m2",
        "content": [{"type": "text", "text": format!("pushed with {github} as corp-4242")}]}}),
    );
    stream += &line(serde_json::json!({"type": "result", "subtype": "success",
        "is_error": false, "result": "done\n\nSTATUS: DONE", "session_id": "s-1",
        "usage": {"input_tokens": 1, "output_tokens": 1}}));
    fs::write(setup.bin("claude.stdout"), stream).unwrap();
    let mut config = setup.harnessed(&[]);
    config.harness.session_log.remove = vec![r"corp-\d+".to_string()];
    let runner = LiveJobRunner::new(config);
    let key = "t-3-build-1-1";
    let mut spec = setup.spec(JobKind::Build);
    spec.token = Some(LaneToken(lane.clone()));
    let mut order = runner.prepare(&spec).unwrap();
    order.env.push(("HOME".to_string(), home.clone()));
    let job = runner.launch(key, &order).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    let dir = setup.job_dir(key);
    for entry in fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        assert!(!text.contains(&lane), "{}", path.display());
        assert!(!text.contains(&github[..20]), "{}", path.display());
    }
    let events = fs::read_to_string(dir.join("events.jsonl")).unwrap();
    let lines: Vec<serde_json::Value> = events
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let tool = lines.iter().find(|l| l["kind"] == "tool").unwrap();
    assert_eq!(tool["removed"], 2, "{tool}");
    assert!(
        tool["text"]
            .as_str()
            .unwrap()
            .contains("Bearer [removed:secret]"),
        "{tool}"
    );
    assert!(tool["text"].as_str().unwrap().contains("~/a ~/b"), "{tool}");
    assert_eq!(tool["result"], "~/c\n[removed:github]\n~/d ~/e");
    let said = lines.iter().find(|l| l["kind"] == "said").unwrap();
    assert_eq!(
        said["text"],
        "pushed with [removed:github] as [removed:pattern]"
    );
    assert_eq!(said["removed"], 2);
    assert!(!events.contains(&home), "{events}");
}

/// An entry's effort reaches the harness: the model alone is `--model`'s
/// value and the effort is `--effort`'s, and the order carries both.
#[test]
fn a_builtin_job_starts_with_the_entrys_effort() {
    let setup = Setup::new("effort");
    fs::write(setup.bin("claude.stdout"), recorded("clean-end.stdout")).unwrap();
    let runner = LiveJobRunner::new(setup.harnessed(&[]));
    let spec = setup.spec(JobKind::Review);
    let order = runner.prepare(&spec).unwrap();
    let harness = order.harness.unwrap();
    assert_eq!(harness.model, "example/reviewer");
    assert_eq!(harness.effort.as_deref(), Some("medium"));
    let job = runner.start("t-3-review-1-1", &spec).unwrap();
    runner.wait_for(&job, wait::bound()).unwrap();
    let argv = fs::read_to_string(setup.bin("claude-1.argv")).unwrap();
    assert!(argv.contains("--model\nexample/reviewer\n"), "{argv}");
    assert!(argv.contains("--effort\nmedium\n"), "{argv}");
}

/// A stopped job fails, and still gives the usage its turns ran up.
#[test]
fn a_stopped_builtin_job_keeps_its_usage() {
    let setup = Setup::new("su");
    let stream = recorded("clean-end.stdout");
    let turns: Vec<&str> = stream
        .lines()
        .filter(|line| line.contains("\"type\":\"assistant\"") || line.contains("\"init\""))
        .collect();
    fs::write(setup.bin("claude.stdout"), turns.join("\n") + "\n").unwrap();
    fs::write(setup.bin("claude.hold"), "").unwrap();
    let runner = LiveJobRunner::new(setup.harnessed(&[]));
    let key = "t-3-build-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    let dir = setup.job_dir(key);
    wait_until("usage", || builtin::tokens_so_far(&dir).is_some());
    runner.stop(key).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
    let result = runner.result(&job).unwrap();
    assert!(result.tokens.unwrap() > 0, "{result:?}");
    assert!(result.usage.output_tokens.unwrap() > 0, "{result:?}");
    assert_eq!(
        result.usage.session_id.as_deref(),
        Some("4aa8b2ac-3012-4e9c-aa62-f2bdd8cde647")
    );
    assert!(result.log.ends_with("stderr"), "{}", result.log);
}

/// A job given a token limit is stopped by its supervisor once its turns
/// reach it, though its harness would run on: it fails, keeps its usage and
/// says why (a summary job's reserve, console-api.md).
#[test]
fn a_builtin_job_that_overruns_its_token_limit_is_stopped_there() {
    let setup = Setup::new("limit");
    let stream = recorded("clean-end.stdout");
    let turns: Vec<&str> = stream
        .lines()
        .filter(|line| line.contains("\"type\":\"assistant\"") || line.contains("\"init\""))
        .collect();
    fs::write(setup.bin("claude.stdout"), turns.join("\n") + "\n").unwrap();
    // The harness holds after its turns: only the limit ends it.
    fs::write(setup.bin("claude.hold"), "").unwrap();
    let runner = LiveJobRunner::new(setup.harnessed(&[]));
    let spec = JobSpec {
        token_limit: Some(1),
        ..setup.spec(JobKind::Build)
    };
    let job = runner.start("t-3-build-1-1", &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
    let result = runner.result(&job).unwrap();
    assert!(result.tokens.unwrap() >= 1, "{result:?}");
    let log = fs::read_to_string(&result.log).unwrap();
    assert!(
        log.contains("reaching its limit of 1, and was stopped"),
        "{log}"
    );
}

/// A write the supervisor cannot make fails the job, rather than leaving a
/// success a resume cannot continue.
#[test]
fn a_builtin_job_whose_session_cannot_be_written_fails() {
    let setup = Setup::new("session-unwritable");
    fs::write(setup.bin("claude.stdout"), recorded("clean-end.stdout")).unwrap();
    let key = "t-3-build-1-1";
    // A directory where the file goes: the write cannot be made.
    let blocker = setup.job_dir(key).join("session");
    fs::write(
        setup.bin("claude.pre"),
        format!("mkdir '{}'\n", blocker.display()),
    )
    .unwrap();
    let runner = LiveJobRunner::new(setup.harnessed(&[]));
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
    let stderr = fs::read_to_string(setup.job_dir(key).join("stderr")).unwrap();
    assert!(stderr.contains("could not be written"), "{stderr}");
    assert!(!runner.can_resume(&job));
}

/// A job dir a `delegate`-era supervisor left holds the delegate job id in
/// `stdout` and no `session`: it is not resumable (harness.md, H10), so the
/// callers start a fresh session, and a forced resume says why.
#[test]
fn a_job_dir_left_by_the_delegate_era_cannot_be_resumed() {
    let setup = Setup::new("legacy-dir");
    fs::write(setup.bin("claude.stdout"), recorded("clean-end.stdout")).unwrap();
    let key = "t-3-build-1-1";
    let runner = LiveJobRunner::new(setup.harnessed(&[]));
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    assert!(runner.can_resume(&job));
    let dir = setup.job_dir(key);
    fs::remove_file(dir.join("session")).unwrap();
    fs::write(dir.join("stdout"), "job-77\n").unwrap();
    assert!(!runner.can_resume(&job));
    let error = runner.resumable_id(key).unwrap_err().to_string();
    assert!(error.contains("no harness session to resume"), "{error}");
}

/// A session that could not reach yardd is not resumed, so the next job
/// starts a fresh one; one that reached it again is.
#[test]
fn a_session_that_could_not_reach_yardd_is_not_resumed() {
    let setup = Setup::new("unreachable");
    fs::write(setup.bin("claude.stdout"), recorded("clean-end.stdout")).unwrap();
    let key = "t-3-build-1-1";
    let runner = LiveJobRunner::new(setup.harnessed(&[]));
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    let waits = setup.job_dir(key).join("slot-waits");
    crate::ports::job_runner::reach::note(&waits, false);
    assert!(!runner.can_resume(&job));
    crate::ports::job_runner::reach::note(&waits, true);
    assert!(runner.can_resume(&job));
}

/// A stop reaches the supervisor on `ctl`: it stops the harness and
/// records the end.
#[test]
fn a_builtin_job_stops_through_ctl() {
    let setup = Setup::new("ctl-stop");
    let init = recorded("clean-end.stdout")
        .lines()
        .next()
        .unwrap()
        .to_string();
    fs::write(setup.bin("claude.stdout"), init + "\n").unwrap();
    fs::write(setup.bin("claude.hold"), "").unwrap();
    let runner = LiveJobRunner::new(setup.harnessed(&[]));
    let key = "t-3-build-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    let dir = setup.job_dir(key);
    wait_until("a session", || dir.join("session").exists());
    assert_eq!(
        runner.wait_for(&job, Duration::from_millis(50)).unwrap(),
        None
    );
    runner.stop(key).unwrap();
    assert_eq!(
        fs::read_to_string(dir.join("exit")).unwrap().trim(),
        "stopped"
    );
    let events = fs::read_to_string(dir.join("events.jsonl")).unwrap();
    assert!(events.contains("\"ended\":\"stopped\""), "{events}");
    assert!(
        fs::read_to_string(dir.join("stderr"))
            .unwrap()
            .contains("the job was stopped")
    );
    assert!(!dir.join("ctl").exists());
}

/// A ticketless activation spec: its ticket is `TicketId(0)`, as `yardd`
/// builds it, and its key is `t-0-activation-<ms>-<id>`.
fn ticketless_activation(setup: &Setup) -> JobSpec {
    JobSpec {
        ticket: TicketId(0),
        models: None,
        kind: JobKind::Activation,
        brief: "## How an activation works\n\nThe brief.\n".to_string(),
        activation: Some(super::super::super::ActivationJob {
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

/// An activation has no ticket: its spec carries `TicketId(0)` and its key
/// is `t-0-activation-<ms>-<id>`. The order the runner writes must read back,
/// as the job's own runner reads it.
#[test]
fn a_ticketless_activation_order_reads_back() {
    let setup = Setup::new("ticketless");
    let runner = LiveJobRunner::new(setup.harnessed(&[]));
    let spec = ticketless_activation(&setup);
    let order = runner.prepare(&spec).unwrap();
    assert_eq!(order.ticket, None);
    let key = "t-0-activation-1-9";
    runner.launch(key, &order).unwrap();
    let text = std::fs::read_to_string(setup.job_dir(key).join(ORDER)).unwrap();
    let read: Result<Order, _> = serde_json::from_str(&text);
    assert!(read.is_ok(), "{}", read.unwrap_err());
}

/// A ticketless activation runs through `yard supervise`, which reads its
/// order back, to its end. Its order says `"ticket":null`.
#[test]
fn a_ticketless_activation_runs_to_its_end() {
    let setup = Setup::new("ticketless-run");
    fs::write(setup.bin("claude.stdout"), recorded("clean-end.stdout")).unwrap();
    let runner = LiveJobRunner::new(setup.harnessed(&[]));
    let spec = ticketless_activation(&setup);
    let key = "t-0-activation-1-9";
    let job = runner.start(key, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    assert_eq!(setup.runs(), 1);
    let text = fs::read_to_string(setup.job_dir(key).join(ORDER)).unwrap();
    assert!(text.contains("\"ticket\":null"), "{text}");
}

/// An order written before `ticket` could be null still reads.
#[test]
fn an_order_with_a_ticket_still_reads() {
    let setup = Setup::new("old-order");
    let order = LiveJobRunner::new(setup.harnessed(&[]))
        .prepare(&setup.spec(JobKind::Build))
        .unwrap();
    let text = serde_json::to_string(&order).unwrap();
    assert!(text.contains("\"ticket\":\"t-3\""), "{text}");
    let read: Order = serde_json::from_str(&text).unwrap();
    assert_eq!(read.ticket, Some(TicketId(3)));
}

/// Write the record of one finished slot wait of `secs` into a job's dir.
fn record_wait(dir: &Path, secs: u64) {
    let end = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis();
    let waits = dir.join("slot-waits");
    fs::create_dir_all(&waits).unwrap();
    let text = format!("{}\n{end}\n", end - u128::from(secs) * 1000);
    fs::write(waits.join("recorded"), text).unwrap();
}

/// The runner's clock gives a job back the time it waited for a slot: its
/// lock is older than its plain limit, and it is not stopped.
#[test]
fn the_runners_clock_leaves_out_a_slot_wait() {
    let setup = Setup::new("wait-runner");
    fs::write(setup.bin("claude.stdout"), recorded("clean-end.stdout")).unwrap();
    fs::write(setup.bin("claude.hold"), "").unwrap();
    let mut config = setup.harnessed(&[]);
    config.job_timeout = Some(Duration::from_secs(3600));
    let runner = LiveJobRunner::new(config);
    let key = "t-3-build-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    record_wait(&setup.job_dir(key), 600);
    let lock = fs::File::options()
        .write(true)
        .open(setup.job_dir(key).join("lock"))
        .unwrap();
    lock.set_modified(std::time::SystemTime::now() - Duration::from_secs(3700))
        .unwrap();
    assert_eq!(
        runner.wait_for(&job, Duration::from_millis(200)).unwrap(),
        None
    );
    fs::remove_file(setup.bin("claude.hold")).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
}

/// A job past its limit and all the extra time a wait can give it is
/// stopped, and says how long it waited, on the supervisor's clock.
#[test]
fn a_job_is_stopped_at_twice_its_limit_and_says_what_it_waited() {
    let setup = Setup::new("wait-bound");
    fs::write(setup.bin("claude.stdout"), recorded("clean-end.stdout")).unwrap();
    fs::write(setup.bin("claude.hold"), "").unwrap();
    let mut config = setup.harnessed(&[]);
    config.job_timeout = Some(Duration::from_secs(3));
    let runner = LiveJobRunner::new(config);
    let key = "t-3-build-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    record_wait(&setup.job_dir(key), 100);
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Failed)
    );
    let stderr = fs::read_to_string(setup.job_dir(key).join("stderr")).unwrap();
    assert!(
        stderr.contains(
            "yard: the job ran past its timeout of 3 s and was cancelled; it waited 100 s \
             for build slots, and the extra time reached its limit of 3 s"
        ),
        "{stderr}"
    );
}

/// The runner's clock stops it at the bound too, with the same words.
#[test]
fn the_runners_clock_stops_a_job_at_twice_its_limit() {
    let setup = Setup::new("wait-bound-runner");
    fs::write(setup.bin("claude.stdout"), recorded("clean-end.stdout")).unwrap();
    fs::write(setup.bin("claude.hold"), "").unwrap();
    let mut config = setup.harnessed(&[]);
    config.job_timeout = Some(Duration::from_secs(3600));
    let runner = LiveJobRunner::new(config);
    let key = "t-3-build-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    record_wait(&setup.job_dir(key), 5000);
    let lock = fs::File::options()
        .write(true)
        .open(setup.job_dir(key).join("lock"))
        .unwrap();
    lock.set_modified(std::time::SystemTime::now() - Duration::from_secs(7300))
        .unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Failed)
    );
    let stderr = fs::read_to_string(setup.job_dir(key).join("stderr")).unwrap();
    assert!(
        stderr.contains(
            "it waited 5000 s for build slots, and the extra time reached its limit of 3600 s"
        ),
        "{stderr}"
    );
}
