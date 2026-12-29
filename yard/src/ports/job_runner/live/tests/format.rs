//! A build or fix job's change is formatted before yard commits it.

use super::*;

/// A stand-in formatter for the format tests: every run of spaces in
/// `lib.rs` becomes one. Its check mode, the check's guard, fails while any
/// run is left.
const STAND_IN_FORMAT: &str = "perl -pi -e 's/  +/ /g' lib.rs";
const STAND_IN_FORMAT_CHECK: &str = "! grep -q '  ' lib.rs";

/// The lane for a format test, with a git identity of its own so a job's
/// commit and its amend can be made, and a `claude.pre` that leaves `lib.rs`
/// badly formatted, then runs `then` in the worktree.
fn format_lane(setup: &Setup, then: &str) -> PathBuf {
    let lane = setup.repo();
    run_git(&lane, &["config", "user.name", "yard test"]);
    run_git(
        &lane,
        &["config", "user.email", "yard-test@example.invalid"],
    );
    fs::write(
        setup.bin("claude.pre"),
        format!("printf 'pub fn   widget()   -> u8 {{ 3 }}\\n' > lib.rs\n{then}\n"),
    )
    .unwrap();
    fs::write(setup.bin("claude.text"), "\"built\"").unwrap();
    lane
}

/// t-540: a build job whose change is badly formatted ends with the repo's
/// `format` run in its worktree, so the commit yard makes of its work holds
/// the formatting and the check's formatter check passes on it.
#[test]
fn a_build_jobs_change_is_formatted_before_yard_commits_it() {
    let setup = Setup::new("format-uncommitted");
    let lane = format_lane(&setup, "");
    let mut live = setup.config();
    live.format = Some(STAND_IN_FORMAT.to_string());
    live.check = STAND_IN_FORMAT_CHECK.to_string();
    let runner = LiveJobRunner::new(live);
    let spec = JobSpec {
        worktree: lane.clone(),
        ..setup.spec(JobKind::Build)
    };
    let order = runner.prepare(&spec).unwrap();
    assert_eq!(order.format.as_deref(), Some(STAND_IN_FORMAT));
    let job = runner.start("t-3-build-1-1", &spec).unwrap();
    let state = runner.wait(&job).unwrap();
    let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
    assert_eq!(state, JobState::Succeeded, "{log}");
    assert_eq!(
        log.trim(),
        "built",
        "a format run that went well says nothing"
    );

    // As the conductor does after a build: commit what the job left.
    let git = LiveGit::new(setup.root.join("clones"), setup.root.join("worktrees"));
    let worktree = crate::ports::git::Git::worktree(&git, "example/widgets", TicketId(3)).unwrap();
    crate::ports::git::Git::commit(&git, &worktree, "t-3: Add the widget").unwrap();
    assert_eq!(
        run_git(&lane, &["show", "HEAD:lib.rs"]),
        "pub fn widget() -> u8 { 3 }"
    );

    let check = JobSpec {
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start("t-3-check-1-1", &check).unwrap();
    let state = runner.wait(&job).unwrap();
    let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
    assert_eq!(state, JobState::Succeeded, "{log}");
}

/// D-540-1: a job that committed its badly formatted change itself has the
/// formatting amended into that commit, so its change stays one commit and
/// nothing is left for yard to commit.
#[test]
fn a_jobs_own_commit_is_amended_with_the_formatting() {
    let setup = Setup::new("format-committed");
    let lane = format_lane(
        &setup,
        "git add lib.rs && git commit --quiet -m 'the widget'",
    );
    let base = run_git(&lane, &["rev-parse", "HEAD"]);
    let mut live = setup.config();
    live.format = Some(STAND_IN_FORMAT.to_string());
    let runner = LiveJobRunner::new(live);
    let spec = JobSpec {
        worktree: lane.clone(),
        ..setup.spec(JobKind::Build)
    };
    let job = runner.start("t-3-build-1-1", &spec).unwrap();
    let state = runner.wait(&job).unwrap();
    let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
    assert_eq!(state, JobState::Succeeded, "{log}");
    assert_eq!(run_git(&lane, &["status", "--porcelain"]), "");
    assert_eq!(run_git(&lane, &["rev-parse", "HEAD~1"]), base);
    assert_eq!(run_git(&lane, &["log", "-1", "--format=%s"]), "the widget");
    assert_eq!(
        run_git(&lane, &["show", "HEAD:lib.rs"]),
        "pub fn widget() -> u8 { 3 }"
    );
}

/// D-540-1: a format command that fails leaves one line in the job's log
/// and the change as the job left it; the job still succeeds.
#[test]
fn a_failed_format_is_one_line_in_the_jobs_log_and_fails_nothing() {
    let setup = Setup::new("format-failed");
    let lane = format_lane(&setup, "");
    let mut live = setup.config();
    live.format = Some(setup.script(
        "failing-format.sh",
        "echo 'error: expected item formatter-env-secret formatter-token-secret' >&2; exit 1",
    ));
    let runner = LiveJobRunner::new(live);
    let spec = JobSpec {
        worktree: lane.clone(),
        token: Some(LaneToken("formatter-token-secret".to_string())),
        ..setup.spec(JobKind::Build)
    };
    let mut order = runner.prepare(&spec).unwrap();
    order.env.push((
        "EXAMPLE_PASSWORD".to_string(),
        "formatter-env-secret".to_string(),
    ));
    let job = runner.launch("t-3-build-1-1", &order).unwrap();
    let state = runner.wait(&job).unwrap();
    let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
    assert_eq!(state, JobState::Succeeded, "{log}");
    let last = log.trim_end().lines().next_back().unwrap();
    assert!(
        last.starts_with("yard: the repo's format command")
            && last.ends_with("exit 1: error: expected item [secret removed] [secret removed]"),
        "{log}"
    );
    for file in ["format", "stderr", "text"] {
        let saved = fs::read_to_string(setup.job_dir("t-3-build-1-1").join(file)).unwrap();
        assert!(!saved.contains("formatter-env-secret"), "{file}: {saved}");
        assert!(!saved.contains("formatter-token-secret"), "{file}: {saved}");
        assert!(
            saved.contains("error: expected item [secret removed] [secret removed]"),
            "{file}: {saved}"
        );
    }
    assert_eq!(
        fs::read_to_string(lane.join("lib.rs")).unwrap(),
        "pub fn   widget()   -> u8 { 3 }\n"
    );
}

/// Only the author's jobs format: a review's order, and a merge repair's,
/// carry no `format`.
#[test]
fn only_build_and_fix_jobs_are_ordered_to_format() {
    let setup = Setup::new("format-kinds");
    let mut live = setup.config();
    live.format = Some(STAND_IN_FORMAT.to_string());
    live.models.insert(
        (JobKind::Fix, Tier::Normal),
        live.models[&(JobKind::Build, Tier::Normal)].clone(),
    );
    let runner = LiveJobRunner::new(live);
    let ordered = |spec: JobSpec| runner.prepare(&spec).unwrap().format;
    assert_eq!(
        ordered(setup.spec(JobKind::Fix)).as_deref(),
        Some(STAND_IN_FORMAT)
    );
    assert_eq!(ordered(setup.spec(JobKind::Review)), None);
    assert_eq!(ordered(setup.spec(JobKind::Check)), None);
    let merge = JobSpec {
        conflict: Some(super::super::super::MergeConflict {
            main: CommitSha("abc".to_string()),
            files: vec!["lib.rs".to_string()],
            generated: Vec::new(),
        }),
        ..setup.spec(JobKind::Fix)
    };
    assert_eq!(ordered(merge), None);
}

/// t-1226: a fix job the idle watchdog stopped after its closing text still
/// has its change formatted, as one that exited does: its handoff decides
/// the job and yard commits what it left, so an unformatted change would
/// fail the check on a format diff no rerun repairs.
#[test]
fn an_idle_stopped_fix_jobs_change_is_formatted() {
    let setup = Setup::new("format-idle");
    let lane = format_lane(&setup, "");
    let line = |value: serde_json::Value| value.to_string() + "\n";
    let mut stream = line(serde_json::json!({"type": "system", "subtype": "init",
        "session_id": "s-1", "model": "m", "claude_code_version": "1"}));
    stream += &line(
        serde_json::json!({"type": "assistant", "message": {"id": "m1",
        "content": [{"type": "text", "text": "Fixed."}]}}),
    );
    fs::write(setup.bin("claude.stdout"), stream).unwrap();
    // The stand-in then holds, writing nothing, until it is killed.
    fs::write(setup.bin("claude.hold"), "").unwrap();
    let mut live = setup.harnessed(&[]);
    live.harness.idle_secs = 1;
    live.format = Some(STAND_IN_FORMAT.to_string());
    live.models.insert(
        (JobKind::Fix, Tier::Normal),
        live.models[&(JobKind::Build, Tier::Normal)].clone(),
    );
    let runner = LiveJobRunner::new(live);
    let spec = JobSpec {
        worktree: lane.clone(),
        ..setup.spec(JobKind::Fix)
    };
    let key = "t-3-fix-1-1";
    let job = runner.start(key, &spec).unwrap();
    runner.wait_for(&job, MINUTE).unwrap();
    let stderr = fs::read_to_string(setup.job_dir(key).join("stderr")).unwrap();
    assert!(
        stderr.contains("yard: the harness gave no output for 1 s and was stopped"),
        "{stderr}"
    );
    assert_eq!(
        fs::read_to_string(lane.join("lib.rs")).unwrap(),
        "pub fn widget() -> u8 { 3 }\n",
        "{stderr}"
    );
}
