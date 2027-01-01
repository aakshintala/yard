//! Shared helpers for slot runner tests; edit when tests in multiple responsibilities need a fixture.

use super::*;
use std::sync::{Arc, Mutex};

mod caller;
mod freer;
mod guard;

/// Whether any process of `group` is left.
pub(super) fn alive(group: libc::pid_t) -> bool {
    // SAFETY: signal 0 only asks.
    unsafe { libc::kill(-group, 0) == 0 }
}

/// The pid `file` holds once its line is complete.
pub(super) fn pid_in(file: &Path) -> Option<libc::pid_t> {
    let text = std::fs::read_to_string(file).ok()?;
    text.strip_suffix('\n')?.parse().ok()
}

/// The events a guard's steps and its command leave, in order.
pub(super) fn steps_run(
    claimed: bool,
    env: Result<Vec<String>, CliError>,
    caller_gone: bool,
    script: &str,
) -> (i32, Vec<String>) {
    let mut command = Process::new("sh");
    command.args(["-c", script]);
    let claimed = if claimed {
        Claimed::Taken
    } else {
        Claimed::Refused
    };
    steps_run_in(&mut command, claimed, env, caller_gone)
}

/// As [`steps_run`], with the claim ending as `claimed`.
pub(super) fn steps_run_claimed(
    claimed: Claimed,
    env: Result<Vec<String>, CliError>,
    caller_gone: bool,
    script: &str,
) -> (i32, Vec<String>) {
    let mut command = Process::new("sh");
    command.args(["-c", script]);
    steps_run_in(&mut command, claimed, env, caller_gone)
}

/// As [`steps_run`], for a command the test has given a caller environment.
pub(super) fn steps_run_in(
    command: &mut Process,
    claimed: Claimed,
    env: Result<Vec<String>, CliError>,
    caller_gone: bool,
) -> (i32, Vec<String>) {
    let events = std::cell::RefCell::new(Vec::new());
    let note = |event: &str| events.borrow_mut().push(event.to_string());
    let (gone, rx) = mpsc::channel::<()>();
    if caller_gone {
        drop(gone);
    }
    let env = std::cell::RefCell::new(Some(env));
    let code = run_guarded(
        command,
        None,
        &rx,
        &Steps {
            record: &|| true,
            claim: &|| {
                note("claim");
                claimed
            },
            env: &|| {
                note("env");
                env.borrow_mut().take().unwrap()
            },
            started: &|_| {
                note("started");
                true
            },
            ended: &|| {},
            built: &|_| {},
            free: &|| note("free"),
            late: &|| false,
            dir: &|| None,
        },
    );
    let events = events.into_inner();
    (code, events)
}

/// A command whose caller's environment holds both Fiber session
/// variables and one other, given through the command, not this process.
pub(super) fn caller_command() -> Process {
    let script = "test -z \"${FIBER_SESSION_ID+set}\" && test -z \"${FIBER_HUB_SESSION+set}\" \
             && test \"$KEPT\" = kept && test \"$X\" = 1";
    let mut command = Process::new("sh");
    command.args(["-c", script]);
    command.env("FIBER_SESSION_ID", "lane-session");
    command.env("FIBER_HUB_SESSION", "lane-hub");
    command.env("KEPT", "kept");
    command
}

/// A lane worktree at `<root>/worktrees/o/r/t-1` with one tracked file in
/// `sub`, the lane's place for `yard slot run`.
pub(super) fn copy_lane(root: &Path) -> PathBuf {
    let lane = root.join("worktrees/o/r/t-1");
    std::fs::create_dir_all(lane.join("sub")).unwrap();
    let git = |args: &[&str]| {
        let out = crate::testing::command("git")
            .arg("-C")
            .arg(&lane)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}");
    };
    git(&["init", "--quiet", "-b", "main"]);
    git(&["config", "user.name", "Yard"]);
    git(&["config", "user.email", "yard@example.invalid"]);
    std::fs::write(lane.join("sub/f.txt"), "plain\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "--quiet", "-m", "base"]);
    lane
}

/// Run `script` through the guard's steps under `slot_copy`, for a caller
/// in `lane/sub`; the guard's code, and the events with what the
/// worktree's `sub/f.txt` held at each.
pub(super) fn copy_run(lane: &Path, copy_back: bool, script: &str) -> (i32, Vec<String>) {
    let taken = serde_json::json!({
        "repo": "o/r", "slot": 1, "job_build_dir": "slot_copy",
        "check_env": ["WARM={slot_dir}/warm"], "copy_back": copy_back,
    });
    let events = std::cell::RefCell::new(Vec::new());
    let hold = copy::Hold::default();
    let (_gone, rx) = mpsc::channel::<()>();
    let mut command = Process::new("sh");
    command.args(["-c", script]);
    let code = run_guarded(
        &mut command,
        None,
        &rx,
        &Steps {
            record: &|| true,
            claim: &|| Claimed::Taken,
            env: &|| {
                let (env, made, _) = slot_env(&taken, lane)?;
                hold.set(made);
                Ok(env)
            },
            dir: &|| hold.dir(&lane.join("sub")),
            started: &|_| true,
            ended: &|| {},
            built: &|_| {},
            free: &|| {
                hold.copy_back(|| Ok::<_, String>(()));
                let seen = std::fs::read_to_string(lane.join("sub/f.txt")).unwrap_or_default();
                events.borrow_mut().push(format!("free {}", seen.trim()));
            },
            late: &|| false,
        },
    );
    (hold.code(code), events.into_inner())
}
