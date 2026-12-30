//! Holding a run: a stand-in program plays recorded streams, so no model is
//! started.
//!
//! No test measures elapsed time. The watchdog reads a clock the test moves
//! (the boundaries are unit tests in `process.rs`); one test uses real time
//! and asserts only that its window fires eventually.

use crate::hermetic;
use crate::serial;

use harness::{Clock, Driver, Ended, Handle, Spec, Usage};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// A scratch directory with a stand-in harness. Attempt N prints
/// `N.stdout`, writes its argv to `N.argv`, the first line of its stdin
/// (the prompt, as a stream-json line) to `N.stdin` and
/// `$PROBE` to `N.env`, then
/// runs `N.sh` when there is one.
fn fake() -> PathBuf {
    let dir = hermetic::temp_path("harness-run");
    std::fs::create_dir_all(&dir).unwrap();
    let script = dir.join("fake-claude");
    std::fs::write(
        &script,
        r#"#!/bin/sh
d="$(dirname "$0")"
n=$(( $(cat "$d/count" 2>/dev/null || echo 0) + 1 ))
echo $n > "$d/count"
printf '%s\n' "$@" > "$d/$n.argv"
head -n 1 > "$d/$n.stdin"
printf '%s' "${PROBE:-}" > "$d/$n.env"
[ -f "$d/$n.stdout" ] && cat "$d/$n.stdout"
[ -f "$d/$n.sh" ] && . "$d/$n.sh"
exit 0
"#,
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    dir
}

fn spec(dir: &Path) -> Spec {
    Spec {
        driver: Driver::Claude,
        program: dir.join("fake-claude").display().to_string(),
        cwd: dir.to_path_buf(),
        model: "claude-sonnet-5-5".into(),
        effort: None,
        prompt: "do it".into(),
        env: vec![("PROBE".into(), "job-1".into())],
        resume: None,
        idle: Duration::from_secs(30),
        tool_idle: Duration::from_secs(30),
        deadline: None,
        grace: Duration::from_secs(2),
        owner_messages: Vec::new(),
        keep_days: None,
        compact_tokens: None,
        startup: None,
        resume_same_level: false,
        status: true,
    }
}

/// The prompt attempt `n` was given: the text of its first stdin line.
fn prompt_of(dir: &Path, n: u32) -> String {
    let line = std::fs::read_to_string(dir.join(format!("{n}.stdin"))).unwrap();
    let line: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert_eq!(line["type"], "user", "{line}");
    line["message"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .to_string()
}

fn stream(name: &str) -> String {
    std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/streams/{name}.stdout")),
    )
    .unwrap()
}

#[test]
fn an_exited_harness_finishes_despite_a_noisy_descendant() {
    let _serial = serial();
    let dir = fake();
    std::fs::write(dir.join("1.stdout"), stream("clean-end")).unwrap();
    // Finite noise keeps failure bounded and leaves no persistent process.
    std::fs::write(
        dir.join("1.sh"),
        "(i=0; while [ $i -lt 80 ]; do echo noise >&2; sleep 0.05; i=$((i+1)); done) &\nexit 0\n",
    )
    .unwrap();
    let mut s = spec(&dir);
    s.deadline = Some((Instant::now() + Duration::from_millis(500)).into());
    s.grace = Duration::from_millis(100);
    let (tx, rx) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        let done = harness::run(&s, &Handle::default(), &mut |_| {});
        tx.send(done).unwrap();
    });
    let completed = rx.recv_timeout(Duration::from_secs(2));
    worker.join().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
    assert!(
        completed.is_ok(),
        "exited harness still waiting after deadline: {completed:?}"
    );
}

#[test]
fn claude_does_not_inherit_unrelated_parent_environment() {
    const MARKER: &str = "YARD_TEST_PARENT_ONLY_2733";
    // hermetic: set by this test for the child it starts
    if std::env::var_os(MARKER).is_none() {
        let output = crate::hermetic::command(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "run::claude_does_not_inherit_unrelated_parent_environment",
                "--nocapture",
            ])
            .env(MARKER, "synthetic")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    let _serial = serial();
    let dir = fake();
    std::fs::write(dir.join("1.stdout"), stream("clean-end")).unwrap();
    std::fs::write(dir.join("1.sh"), "printf '%s|%s' \"${YARD_TEST_PARENT_ONLY_2733:-}\" \"${ANTHROPIC_API_KEY:-}\" > \"$d/observed\"\n").unwrap();
    let mut s = spec(&dir);
    s.env
        .push(("ANTHROPIC_API_KEY".into(), "synthetic-sign-in".into()));
    harness::run(&s, &Handle::default(), &mut |_| {});
    let observed = std::fs::read_to_string(dir.join("observed")).unwrap();
    std::fs::remove_dir_all(dir).unwrap();
    assert_eq!(observed, "|synthetic-sign-in");
}

#[test]
fn a_clean_run_reports_the_harness_cost_and_carries_the_env() {
    let _serial = serial();
    let dir = fake();
    std::fs::write(dir.join("1.stdout"), stream("clean-end")).unwrap();
    let mut events = 0;
    let done = harness::run(&spec(&dir), &Handle::default(), &mut |_| events += 1);
    assert_eq!(done.status, "DONE");
    assert_eq!(done.retries, 0);
    assert_eq!(done.cost_usd, Some(0.00446546));
    assert!(!done.cost_estimated);
    assert!(events >= 3);
    assert_eq!(std::fs::read_to_string(dir.join("1.env")).unwrap(), "job-1");
    let argv = std::fs::read_to_string(dir.join("1.argv")).unwrap();
    assert!(argv.contains("--session-id\n"), "{argv}");
    assert!(!argv.contains("do it"), "{argv}");
    let stdin = prompt_of(&dir, 1);
    assert!(stdin.starts_with("do it"), "{stdin}");
    assert!(stdin.contains("STATUS: NEEDS_CONTEXT."), "{stdin}");
}

/// A run that ends through `yard job end` (`status` unset) is given no
/// status instruction, and a `STATUS:` line it writes anyway is not read:
/// a clean end is DONE whatever the line says. One that reports through the
/// line reads it.
#[test]
fn a_run_with_no_status_line_gets_no_instruction_and_its_line_is_ignored() {
    let _serial = serial();
    let blocked = stream("clean-end").replace("STATUS: DONE", "STATUS: BLOCKED");
    let dir = fake();
    std::fs::write(dir.join("1.stdout"), &blocked).unwrap();
    let mut s = spec(&dir);
    s.status = false;
    let done = harness::run(&s, &Handle::default(), &mut |_| {});
    assert_eq!(done.status, "DONE");
    assert_eq!(prompt_of(&dir, 1), "do it");

    let dir = fake();
    std::fs::write(dir.join("1.stdout"), &blocked).unwrap();
    let done = harness::run(&spec(&dir), &Handle::default(), &mut |_| {});
    assert_eq!(done.status, "BLOCKED");
}

/// The deadline is read again as the run goes: one whose plain time has
/// passed, with extra time still to come, does not stop it.
#[test]
fn a_run_reads_its_deadlines_extra_time() {
    let _serial = serial();
    let dir = fake();
    std::fs::write(dir.join("1.stdout"), stream("clean-end")).unwrap();
    let mut s = spec(&dir);
    s.deadline = Some(harness::Deadline::extended(
        std::time::Instant::now(),
        || Duration::from_secs(3600),
    ));
    let done = harness::run(&s, &Handle::default(), &mut |_| {});
    assert_eq!(done.status, "DONE");
}

/// A run that reported no usage has no cost: its zero counts are not priced
/// into an estimate of $0, though its model has a price.
#[test]
fn a_run_with_no_usage_has_no_cost() {
    let _serial = serial();
    let dir = fake();
    let done = harness::run(&spec(&dir), &Handle::default(), &mut |_| {});
    assert_eq!(done.usage, Usage::default());
    assert_eq!(done.cost_usd, None);
    assert!(!done.cost_estimated);
}

/// A brief longer than an argument can be reaches the harness whole, and
/// the effort of the entry is passed on.
#[test]
fn a_long_brief_goes_in_on_stdin_and_the_effort_on_argv() {
    let _serial = serial();
    let dir = fake();
    std::fs::write(dir.join("1.stdout"), stream("clean-end")).unwrap();
    let mut s = spec(&dir);
    s.prompt = "x".repeat(4 * 1024 * 1024);
    s.effort = Some("high".into());
    let done = harness::run(&s, &Handle::default(), &mut |_| {});
    assert_eq!(done.status, "DONE");
    let stdin = prompt_of(&dir, 1);
    assert!(stdin.starts_with(&s.prompt));
    let argv = std::fs::read_to_string(dir.join("1.argv")).unwrap();
    assert!(argv.contains("--effort\nhigh\n"), "{argv}");
}

/// A 529 is resumed once; usage adds up over both attempts and the cost
/// becomes an estimate when an attempt reported none.
#[test]
fn a_passing_failure_is_resumed_and_usage_summed() {
    let _serial = serial();
    let dir = fake();
    std::fs::write(
        dir.join("1.stdout"),
        concat!(
            r#"{"type":"system","subtype":"init","session_id":"s-1","model":"claude-sonnet-5-5","claude_code_version":"2.1.337"}"#,
            "\n",
            r#"{"type":"result","is_error":true,"result":"API Error: 529 Overloaded","api_error_status":529,"session_id":"s-1","usage":{"input_tokens":10,"output_tokens":5}}"#,
            "\n"
        ),
    )
    .unwrap();
    std::fs::write(dir.join("2.stdout"), stream("resumed")).unwrap();
    let done = harness::run(&spec(&dir), &Handle::default(), &mut |_| {});
    assert_eq!(done.retries, 1);
    assert_eq!(done.status, "DONE");
    assert_eq!(
        done.usage,
        Usage {
            input: 12,
            output: 21,
            cache_read: 30092,
            cache_write: 623
        }
    );
    assert!(done.cost_estimated);
    assert!(done.cost_usd.unwrap() > 0.0);
    let argv = std::fs::read_to_string(dir.join("2.argv")).unwrap();
    assert!(argv.contains("--resume\ns-1\n"), "{argv}");
}

/// Time the test moves. It stands still until `advance`, so a window runs
/// out when the test says and not when the machine is slow or fast.
struct Fake {
    base: Instant,
    ms: std::sync::atomic::AtomicU64,
}

impl Fake {
    fn new() -> Self {
        Fake {
            base: Instant::now(),
            ms: Default::default(),
        }
    }

    fn advance(&self, by: Duration) {
        self.ms
            .fetch_add(by.as_millis() as u64, std::sync::atomic::Ordering::SeqCst);
    }
}

impl harness::Clock for Fake {
    fn now(&self) -> Instant {
        self.base + Duration::from_millis(self.ms.load(std::sync::atomic::Ordering::SeqCst))
    }
}

/// Runs with the stand-in holding after its output, and moves the clock by
/// `by` when the stream first shows its session: the output before that
/// line has been read by then, so which window applies is settled.
fn run_then_advance(s: &Spec, by: Duration) -> harness::Finished {
    let clock = Fake::new();
    harness::run_with_clock(s, &Handle::default(), &clock, &mut |event| {
        if matches!(event, harness::Event::Session(_)) {
            clock.advance(by);
        }
    })
}

const HOLD: &str = "sleep 30\n";

fn session_line() -> String {
    stream("clean-end").lines().next().unwrap().to_string() + "\n"
}

#[test]
fn a_silent_harness_is_stopped_after_the_idle_window() {
    let _serial = serial();
    let dir = fake();
    std::fs::write(
        dir.join("1.stdout"),
        "{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"s\"}\n",
    )
    .unwrap();
    std::fs::write(dir.join("1.sh"), HOLD).unwrap();
    let done = run_then_advance(&spec(&dir), Duration::from_secs(31));
    assert_eq!(done.last.ended, Ended::Idle);
    assert_eq!(
        done.last.in_flight,
        Some(harness::InFlight::ModelRequest { after_tool: None })
    );
    assert_eq!(done.status, "ERROR");
}

/// The one test on real time. It asserts only that the window fires
/// eventually; a slow machine makes it slower, never wrong. The stand-in
/// never exits by itself, so only the watchdog can end the run.
#[test]
fn the_idle_window_fires_on_real_time() {
    let _serial = serial();
    let dir = fake();
    std::fs::write(dir.join("1.sh"), "sleep 3600\n").unwrap();
    let mut s = spec(&dir);
    s.idle = Duration::from_secs(1);
    let done = harness::run(&s, &Handle::default(), &mut |_| {});
    assert_eq!(done.last.ended, Ended::Idle);
}

#[test]
fn the_tool_window_applies_while_a_tool_runs() {
    let _serial = serial();
    let dir = fake();
    // The tool call carries the session, so the clock moves once it is read.
    std::fs::write(
        dir.join("1.stdout"),
        concat!(
            r#"{"type":"assistant","session_id":"s","message":{"id":"m","content":[{"type":"tool_use","name":"Bash"}]}}"#,
            "\n"
        ),
    )
    .unwrap();
    std::fs::write(dir.join("1.sh"), HOLD).unwrap();
    let mut s = spec(&dir);
    // The plain window is long: only the tool window can end this run.
    s.idle = Duration::from_secs(600);
    s.tool_idle = Duration::from_secs(30);
    let done = run_then_advance(&s, Duration::from_secs(31));
    assert_eq!(done.last.ended, Ended::ToolIdle);
}

/// After a tool's result the plain window applies again.
#[test]
fn the_plain_window_applies_once_a_tool_has_answered() {
    let _serial = serial();
    let dir = fake();
    std::fs::write(
        dir.join("1.stdout"),
        concat!(
            r#"{"type":"assistant","message":{"id":"m","content":[{"type":"tool_use","id":"t"}]}}"#,
            "\n",
            r#"{"type":"user","session_id":"s","message":{"content":[{"type":"tool_result","tool_use_id":"t"}]}}"#,
            "\n"
        ),
    )
    .unwrap();
    std::fs::write(dir.join("1.sh"), HOLD).unwrap();
    let mut s = spec(&dir);
    s.idle = Duration::from_secs(30);
    s.tool_idle = Duration::from_secs(600);
    let done = run_then_advance(&s, Duration::from_secs(31));
    assert_eq!(done.last.ended, Ended::Idle);
}

#[test]
fn a_stop_and_a_deadline_end_the_run() {
    let _serial = serial();
    let dir = fake();
    // The stand-in shows its session, then holds. The stop is asked for
    // when the session event arrives: the run is known to be up.
    std::fs::write(dir.join("1.stdout"), session_line()).unwrap();
    std::fs::write(dir.join("1.sh"), HOLD).unwrap();
    let handle = Handle::default();
    let done = harness::run(&spec(&dir), &handle, &mut |event| {
        if matches!(event, harness::Event::Session(_)) {
            handle.stop();
        }
    });
    assert_eq!(done.last.ended, Ended::Stopped);
    assert_eq!(handle.send("late"), harness::Sent::Ended);

    let dir = fake();
    std::fs::write(dir.join("1.sh"), HOLD).unwrap();
    let clock = Fake::new();
    let mut s = spec(&dir);
    // Already due on a clock that stands still.
    s.deadline = Some(clock.now().into());
    let done = harness::run_with_clock(&s, &Handle::default(), &clock, &mut |_| {});
    assert_eq!(done.last.ended, Ended::TimedOut);
}

/// A harness that closes its stdout and stderr and runs on is still held to
/// the windows, the deadline and a stop.
#[test]
fn a_harness_with_closed_pipes_is_still_watched() {
    let _serial = serial();
    // Shows its session, closes its pipes, holds.
    let silent = || {
        let dir = fake();
        std::fs::write(dir.join("1.stdout"), session_line()).unwrap();
        std::fs::write(dir.join("1.sh"), format!("exec >&- 2>&-\n{HOLD}")).unwrap();
        dir
    };
    let dir = silent();
    let clock = Fake::new();
    let mut s = spec(&dir);
    s.deadline = Some(clock.now().into());
    let done = harness::run_with_clock(&s, &Handle::default(), &clock, &mut |_| {});
    assert_eq!(done.last.ended, Ended::TimedOut);

    let dir = silent();
    let done = run_then_advance(&spec(&dir), Duration::from_secs(31));
    assert_eq!(done.last.ended, Ended::Idle);

    let dir = silent();
    let handle = Handle::default();
    handle.stop();
    let done = harness::run(&spec(&dir), &handle, &mut |_| {});
    assert_eq!(done.last.ended, Ended::Stopped);
}

#[test]
fn a_missing_program_is_an_error() {
    let _serial = serial();
    let dir = fake();
    let mut s = spec(&dir);
    s.program = dir.join("no-such-harness").display().to_string();
    let done = harness::run(&s, &Handle::default(), &mut |_| {});
    assert_eq!(done.status, "ERROR");
    let error = done.last.error.unwrap();
    let start = format!("cannot start {} in {}", s.program, s.cwd.display());
    assert!(error.contains(&start), "{error}");
    let program = format!("the program {} was refused", s.program);
    assert!(error.contains(&program), "{error}");
    assert!(error.contains(&format!("as user {}", user())), "{error}");
}

#[test]
fn a_start_folder_that_cannot_be_entered_is_named_with_the_user() {
    use std::os::unix::fs::PermissionsExt;
    // Root enters any folder.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let _serial = serial();
    let dir = fake();
    let locked = dir.join("locked");
    std::fs::create_dir(&locked).unwrap();
    let mode = std::fs::Permissions::from_mode;
    std::fs::set_permissions(&locked, mode(0o000)).unwrap();
    let mut s = spec(&dir);
    s.cwd = locked.clone();
    let done = harness::run(&s, &Handle::default(), &mut |_| {});
    std::fs::set_permissions(&locked, mode(0o755)).unwrap();
    let error = done.last.error.unwrap();
    let start = format!("cannot start {} in {}", s.program, locked.display());
    assert!(error.contains(&start), "{error}");
    let folder = format!("the start folder {} was refused", locked.display());
    assert!(error.contains(&folder), "{error}");
    assert!(error.contains(&format!("as user {}", user())), "{error}");
}

fn user() -> String {
    let id = hermetic::command("id").arg("-un").output().unwrap();
    String::from_utf8(id.stdout).unwrap().trim().to_string()
}

/// A clock that counts its reads, so a test can tell the watchdog has read
/// the time again after the test moved it.
struct Counting {
    fake: Fake,
    reads: std::sync::atomic::AtomicUsize,
}

impl harness::Clock for Counting {
    fn now(&self) -> Instant {
        self.reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.fake.now()
    }
}

/// A call waiting on the owner holds the idle windows: the clock passes
/// both, the stand-in stays alive until the watchdog has read the advanced
/// clock twice (so a whole check of it ran), and the run then ends when the
/// harness exits. The hold goes with its guard, so a later silence is idle
/// again.
#[test]
fn a_hold_keeps_the_idle_windows_from_firing() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let _serial = serial();
    let dir = fake();
    std::fs::write(dir.join("1.stdout"), session_line()).unwrap();
    // Alive until the test says the advanced clock was checked.
    std::fs::write(
        dir.join("1.sh"),
        "while [ ! -e \"$d/release\" ]; do sleep 0.05; done\n",
    )
    .unwrap();
    let handle = Handle::default();
    let hold = handle.hold();
    let clock = Counting {
        fake: Fake::new(),
        reads: AtomicUsize::new(0),
    };
    // Reads at the advance, plus one: 0 until the advance happens.
    let advanced_at = AtomicUsize::new(0);
    let over = std::sync::atomic::AtomicBool::new(false);
    let done = std::thread::scope(|scope| {
        scope.spawn(|| {
            // Two reads past the advance: the first is a check of the
            // advanced clock, the second is the next one, so the first is
            // over.
            while !over.load(Ordering::SeqCst)
                && (advanced_at.load(Ordering::SeqCst) == 0
                    || clock.reads.load(Ordering::SeqCst) < advanced_at.load(Ordering::SeqCst) + 2)
            {
                std::thread::sleep(Duration::from_millis(10));
            }
            std::fs::write(dir.join("release"), "").unwrap();
        });
        let done = harness::run_with_clock(&spec(&dir), &handle, &clock, &mut |event| {
            if matches!(event, harness::Event::Session(_)) {
                clock.fake.advance(Duration::from_secs(31));
                advanced_at.store(clock.reads.load(Ordering::SeqCst) + 1, Ordering::SeqCst);
            }
        });
        over.store(true, Ordering::SeqCst);
        done
    });
    assert_eq!(done.last.ended, Ended::Exited);
    drop(hold);

    let dir = fake();
    std::fs::write(dir.join("1.stdout"), session_line()).unwrap();
    std::fs::write(dir.join("1.sh"), HOLD).unwrap();
    let done = run_then_advance(&spec(&dir), Duration::from_secs(31));
    assert_eq!(done.last.ended, Ended::Idle);
}

/// No run is started with a permission prompt tool, its MCP config or the
/// MCP client's timeout (t-1183).
#[test]
fn a_run_names_no_permission_prompt_tool() {
    let _serial = serial();
    let dir = fake();
    std::fs::write(dir.join("1.stdout"), stream("clean-end")).unwrap();
    std::fs::write(
        dir.join("1.sh"),
        "printf '%s' \"${MCP_TOOL_TIMEOUT-unset}\" > \"$d/1.timeout\"\n",
    )
    .unwrap();
    harness::run(&spec(&dir), &Handle::default(), &mut |_| {});
    let argv = std::fs::read_to_string(dir.join("1.argv")).unwrap();
    assert!(!argv.contains("--permission-prompt-tool"), "{argv}");
    assert!(!argv.contains("--mcp-config"), "{argv}");
    let timeout = std::fs::read_to_string(dir.join("1.timeout")).unwrap();
    assert_eq!(timeout, "unset");
}

#[test]
fn an_activation_starts_stripped_with_its_fixed_part_in_the_system_prompt() {
    let _serial = serial();
    let dir = fake();
    std::fs::write(dir.join("1.stdout"), stream("clean-end")).unwrap();
    std::fs::write(
        dir.join("1.sh"),
        "printf '%s %s' \"$CLAUDE_CODE_DISABLE_CLAUDE_MDS\" \"$ENABLE_CLAUDEAI_MCP_SERVERS\" > \"$d/1.strip\"\n",
    )
    .unwrap();
    let system = dir.join("system.md");
    let settings = dir.join("settings.json");
    let stripped = Spec {
        startup: Some(harness::Startup {
            one_shot: false,
            tools: Some(vec!["Bash".into()]),
            system_file: Some(system.clone()),
            settings_file: Some(settings.clone()),
        }),
        keep_days: Some(60),
        ..spec(&dir)
    };
    let done = harness::run(&stripped, &Handle::default(), &mut |_| {});
    assert_eq!(done.status, "DONE");
    let argv = std::fs::read_to_string(dir.join("1.argv")).unwrap();
    assert!(argv.contains("--disable-slash-commands\n"), "{argv}");
    assert!(argv.contains("--tools\nBash\n"), "{argv}");
    assert!(argv.contains("--strict-mcp-config\n"), "{argv}");
    let file = format!("--append-system-prompt-file\n{}\n", system.display());
    assert!(argv.contains(&file), "{argv}");
    // Its settings file is the one `--settings`: Claude Code takes the last
    // only, so the retention setting is in the file, not an argument.
    let file = format!("--settings\n{}\n", settings.display());
    assert!(argv.contains(&file), "{argv}");
    assert_eq!(argv.matches("--settings\n").count(), 1, "{argv}");
    assert!(!argv.contains("cleanupPeriodDays"), "{argv}");
    assert_eq!(
        std::fs::read_to_string(dir.join("1.strip")).unwrap(),
        "1 false"
    );
    // A job with no startup gets none of it.
    let dir = fake();
    std::fs::write(dir.join("1.stdout"), stream("clean-end")).unwrap();
    harness::run(&spec(&dir), &Handle::default(), &mut |_| {});
    let argv = std::fs::read_to_string(dir.join("1.argv")).unwrap();
    assert!(!argv.contains("--disable-slash-commands"), "{argv}");
    assert!(!argv.contains("--append-system-prompt-file"), "{argv}");
}

#[test]
fn each_process_harness_gets_its_sign_in_and_nothing_unlisted() {
    let _guard = crate::serial();
    const CHILD: &str = "YARD_TEST_ENV_CHILD";
    const EXTRA: &str = "MADE_UP_EXTRA_2733";
    // hermetic: set by this test for the child it starts
    if std::env::var_os(CHILD).is_none() {
        let out = crate::hermetic::command(std::env::current_exe().unwrap())
            .args(["each_process_harness_gets_its_sign_in", "--nocapture"])
            .env(CHILD, "1")
            .env(EXTRA, "made-up-value")
            .env("ANTHROPIC_API_KEY", "claude-sign-in")
            .env("GEMINI_API_KEY", "agy-sign-in")
            .env("XAI_API_KEY", "grok-api-key")
            .env("OPENAI_API_KEY", "parent-key")
            .env("CODEX_HOME", "codex-sign-in")
            .env("RUSTC_WRAPPER", "parent-wrapper")
            .env("CARGO_REGISTRY_TOKEN", "registry-token")
            .env("YARD_SET_ENV", "SET_FOR_THIS_JOB")
            .env("SET_FOR_THIS_JOB", "yes")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "the child failed: {} {}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        return;
    }
    for (driver, sign_in) in [
        (Driver::Claude, Some("ANTHROPIC_API_KEY=claude-sign-in")),
        (Driver::Antigravity, Some("GEMINI_API_KEY=agy-sign-in")),
        (Driver::Codex, Some("CODEX_HOME=codex-sign-in")),
        // Grok Build signs in from a file under HOME.
        (Driver::Grok, None),
    ] {
        let dir = fake();
        std::fs::write(
            dir.join("fake-claude"),
            "#!/bin/sh\nd=\"$(dirname \"$0\")\"\nif [ \"$1\" = --version ] || [ \"$2\" = --version ]; then echo stub; exit; fi\nif [ \"$1\" = login ]; then env > \"$d/login-env\"; exit 0; fi\nenv > \"$d/observed\"\ncat >/dev/null\n",
        )
        .unwrap();
        let mut spec = spec(&dir);
        spec.driver = driver;
        if driver == Driver::Codex {
            spec.env
                .push(("OPENAI_API_KEY".into(), "explicit-key".into()));
            spec.env
                .push(("RUSTC_WRAPPER".into(), "explicit-wrapper".into()));
        }
        harness::run(&spec, &Handle::default(), &mut |_| {});
        let seen = std::fs::read_to_string(dir.join("observed")).unwrap();
        assert!(harness::env::dropped(driver, &spec.env).contains(&EXTRA.to_string()));
        let has = |line: &str| seen.lines().any(|seen| seen == line);
        assert!(!seen.contains(EXTRA), "{driver:?}: unlisted name passed");
        assert!(!seen.contains("CARGO_REGISTRY_TOKEN"), "{driver:?}");
        assert!(!seen.contains("XAI_API_KEY"), "{driver:?}");
        assert!(!seen.contains("OPENAI_API_KEY"), "{driver:?}");
        if driver == Driver::Codex {
            assert!(has("RUSTC_WRAPPER=explicit-wrapper"));
            let login = std::fs::read_to_string(dir.join("login-env")).unwrap();
            assert!(!login.contains("OPENAI_API_KEY"));
            assert!(login.lines().any(|line| line == "CODEX_HOME=codex-sign-in"));
            assert!(
                login
                    .lines()
                    .any(|line| line == "RUSTC_WRAPPER=explicit-wrapper")
            );
        }
        assert!(has("SET_FOR_THIS_JOB=yes"), "{driver:?}");
        assert!(
            seen.contains("\nHOME=") || seen.starts_with("HOME="),
            "{driver:?}: no HOME"
        );
        for line in [
            "ANTHROPIC_API_KEY=claude-sign-in",
            "GEMINI_API_KEY=agy-sign-in",
            "CODEX_HOME=codex-sign-in",
        ] {
            assert_eq!(has(line), sign_in == Some(line), "{driver:?}: {line}");
        }
    }
}
