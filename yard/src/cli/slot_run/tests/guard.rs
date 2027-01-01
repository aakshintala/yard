//! Slot runner guard tests; edit when guard behavior changes.

use super::*;

/// A claim the host's CPU pressure holds is asked again until it goes
/// through, or the caller leaves; any other refusal ends it at once
/// (repos.md section 3).
#[test]
fn a_claim_held_for_cpu_pressure_is_asked_again_until_it_is_taken() {
    let held = || {
        Err(CliError::Service(format!(
            "keeping the claim: {CPU_HELD}: 80"
        )))
    };
    let mut asks = 0;
    let claimed = claim_waiting(Duration::ZERO, &|| false, &|_| false, &|| None, || {
        asks += 1;
        if asks < 6 { held() } else { Ok(()) }
    });
    assert_eq!(claimed, Claimed::Taken);
    assert_eq!(asks, 6);

    let asks = std::cell::Cell::new(0);
    let claimed = claim_waiting(
        Duration::ZERO,
        &|| asks.get() >= 2,
        &|_| false,
        &|| None,
        || {
            asks.set(asks.get() + 1);
            held()
        },
    );
    assert_eq!(claimed, Claimed::Refused, "the caller left");

    let mut asks = 0;
    let claimed = claim_waiting(Duration::ZERO, &|| false, &|_| false, &|| None, || {
        asks += 1;
        Err(CliError::Service("given back".to_string()))
    });
    assert_eq!(claimed, Claimed::Refused);
    assert_eq!(asks, 1);
}

/// D-646-1: a claim still held for CPU pressure past the caller's cap
/// ends, told the reason; the guard frees the slot, runs nothing and
/// exits 75.
#[test]
fn a_claim_held_past_the_cap_gives_up_and_the_guard_exits_75() {
    let reasons = std::cell::RefCell::new(Vec::new());
    let asks = std::cell::Cell::new(0);
    let claimed = claim_waiting(
        Duration::ZERO,
        &|| false,
        &|why| {
            reasons.borrow_mut().push(why.to_string());
            asks.get() >= 3
        },
        &|| None,
        || {
            asks.set(asks.get() + 1);
            Err(CliError::Service(format!(
                "keeping the claim: {CPU_HELD}: 80"
            )))
        },
    );
    assert_eq!(claimed, Claimed::OutOfTime);
    assert_eq!(asks.get(), 3);
    assert_eq!(reasons.borrow().last().unwrap(), &format!("{CPU_HELD}: 80"));

    let (code, events) = steps_run_claimed(Claimed::OutOfTime, Ok(vec![]), false, "exit 0");
    assert_eq!(code, EXIT_NO_SLOT);
    assert_eq!(events, ["claim", "free"]);
}

/// The cap's deadline rides in the take's answer to the guard; past it
/// the guard is out of time, before it, or with none, it is not. The
/// time is a fixed one, not the wall clock's.
#[test]
fn the_guard_reads_the_cap_from_the_take_s_answer() {
    let answer = std::ffi::OsString::from(
        serde_json::json!({ "max_wait": { "secs": 2, "until_ms": 5_000 } }).to_string(),
    );
    assert!(out_of_time_at(&answer, "held", 5_000));
    assert!(out_of_time_at(&answer, "held", 9_000));
    assert!(!out_of_time_at(&answer, "held", 4_999));
    assert!(!out_of_time_at(std::ffi::OsStr::new("{}"), "held", 9_000));
    assert_eq!(
        time_left_at(&answer, 4_000),
        Some(Duration::from_millis(1_001))
    );
    assert_eq!(time_left_at(&answer, 9_000), Some(Duration::from_millis(1)));
    assert_eq!(time_left_at(std::ffi::OsStr::new("{}"), 0), None);
}

#[test]
fn late_granted_slot_keeps_command_after_directory_preparation() {
    let now_ms = std::cell::Cell::new(539_000_u64);
    let taken = std::ffi::OsString::from(
        serde_json::json!({"max_wait": {"secs": 540, "until_ms": 540_000}}).to_string(),
    );
    let started = std::cell::Cell::new(false);
    let (_alive, caller_gone) = mpsc::channel::<()>();
    let mut command = Process::new("true");
    let code = run_guarded(
        &mut command,
        None,
        &caller_gone,
        &Steps {
            record: &|| true,
            claim: &|| {
                assert!(now_ms.get() < 540_000);
                Claimed::Taken
            },
            env: &|| {
                // Two seconds of preparation after a grant with one second left.
                now_ms.set(now_ms.get() + 2_000);
                Ok(vec![])
            },
            started: &|_| {
                started.set(true);
                true
            },
            ended: &|| {},
            built: &|_| {},
            free: &|| {},
            late: &|| {
                out_of_time_at(
                    &taken,
                    "the slot's directory was not ready in time",
                    now_ms.get(),
                )
            },
            dir: &|| None,
        },
    );
    assert_eq!(
        code, 0,
        "a granted slot must survive preparation past the wait deadline"
    );
    assert!(started.get());
}

/// The directory has [`PREPARE_GRACE_SECS`] past the wait's cap, and the
/// two end before a harness's ~600 s tool timeout.
#[test]
fn preparation_has_its_own_limit_past_the_wait() {
    let answer = std::ffi::OsString::from(
        serde_json::json!({ "max_wait": { "secs": 540, "until_ms": 540_000 } }).to_string(),
    );
    let end = 540_000 + PREPARE_GRACE_SECS * 1_000;
    assert!(!out_of_time_at(&answer, NOT_READY, end - 1));
    assert!(out_of_time_at(&answer, NOT_READY, end));
    const { assert!(MAX_WAIT_SECS + PREPARE_GRACE_SECS < 600) };
}

/// A setup that took longer than its limit runs nothing: the slot is freed
/// and the guard exits 75.
#[test]
fn a_directory_made_past_the_cap_runs_nothing_and_exits_75() {
    let events = std::cell::RefCell::new(Vec::new());
    let note = |what: &'static str| events.borrow_mut().push(what);
    let (_gone, caller_gone) = mpsc::channel::<()>();
    let mut command = Process::new("true");
    let code = run_guarded(
        &mut command,
        None,
        &caller_gone,
        &Steps {
            record: &|| true,
            claim: &|| Claimed::Taken,
            env: &|| {
                note("env");
                Ok(vec![])
            },
            started: &|_| {
                note("started");
                true
            },
            ended: &|| {},
            built: &|_| {},
            free: &|| note("free"),
            late: &|| true,
            dir: &|| None,
        },
    );
    assert_eq!(code, EXIT_NO_SLOT);
    assert_eq!(*events.borrow(), ["env", "free"]);
}

/// A cap too long to add to the clock is no cap, not a panic.
#[test]
fn a_cap_too_long_for_the_clock_does_not_panic() {
    let ask = |_: Command, _: String, _: Option<Duration>| {
        Ok(Output {
            value: serde_json::json!({ "held": "slots", "why": "w" }),
            text: String::new(),
            code: 0,
            raw: false,
            notes: Vec::new(),
        })
    };
    let mut asks = 0;
    let mut counting = |command, input, within| {
        asks += 1;
        match asks {
            3 => Err(CliError::Usage("stop".to_string())),
            _ => ask(command, input, within),
        }
    };
    let result = run("job", &["true".to_string()], u64::MAX, None, &mut counting);
    assert!(matches!(result, Err(CliError::Usage(_))));
}

/// A claim that goes through after the cap is given back, and a pause
/// never runs past it.
#[test]
fn a_claim_that_succeeds_after_the_cap_is_out_of_time_and_the_pause_is_bounded() {
    let claimed = claim_waiting(Duration::ZERO, &|| false, &|_| true, &|| None, || Ok(()));
    assert_eq!(claimed, Claimed::OutOfTime);

    let started = Instant::now();
    let asks = std::cell::Cell::new(0);
    let late = std::cell::Cell::new(false);
    let claimed = claim_waiting(
        Duration::from_secs(60),
        &|| false,
        &|_| late.get(),
        &|| Some(Duration::from_millis(20)),
        || {
            asks.set(asks.get() + 1);
            late.set(asks.get() >= 2);
            match asks.get() {
                1 => Err(CliError::Service(format!("x: {CPU_HELD}"))),
                _ => Ok(()),
            }
        },
    );
    assert_eq!(claimed, Claimed::OutOfTime);
    assert!(started.elapsed() < Duration::from_secs(30));
}

#[test]
fn when_the_caller_dies_no_process_of_the_group_is_left_when_the_slot_frees() {
    let dir = crate::testing::TempDir::new("slot", "guard");
    let (pid_file, child_file) = (dir.join("pid"), dir.join("child"));
    // The command, its group's leader, says its pid: the group's id. It
    // leaves a child of its own in the group and says that pid after the
    // child is started, so the caller dies only once the child lives.
    let mut command = Process::new("sh");
    command.args([
        "-c",
        &format!(
            "echo $$ > {}; sleep 300 & echo $! > {}; sleep 300",
            pid_file.display(),
            child_file.display()
        ),
    ]);
    let (gone, caller_gone) = mpsc::channel();
    let watched = child_file.clone();
    std::thread::spawn(move || {
        while pid_in(&watched).is_none() {
            std::thread::sleep(Duration::from_millis(10));
        }
        // The caller dies: its end of the pipe closes.
        drop(gone);
    });
    let left = Arc::new(Mutex::new(None));
    let at_free = left.clone();
    let ended = guard(
        &mut command,
        None,
        &caller_gone,
        |_| true,
        || {
            let group = pid_in(&pid_file).unwrap();
            let child = pid_in(&child_file).unwrap();
            // SAFETY: signal 0 only asks.
            let child_alive = unsafe { libc::kill(child, 0) } == 0;
            *at_free.lock().unwrap() = Some((alive(group), child_alive));
        },
    )
    .unwrap();
    assert_eq!(ended, Ended::CallerGone);
    assert_eq!(
        *left.lock().unwrap(),
        Some((false, false)),
        "a process of the group was alive at the free"
    );
}

#[test]
fn a_command_past_the_timeout_is_killed_before_the_slot_frees() {
    let (_gone, caller_gone) = mpsc::channel::<()>();
    let mut command = Process::new("sh");
    command.args(["-c", "sleep 300"]);
    let freed = Arc::new(Mutex::new(false));
    let at_free = freed.clone();
    let ended = guard(
        &mut command,
        Some(Duration::from_millis(200)),
        &caller_gone,
        |_| true,
        || *at_free.lock().unwrap() = true,
    )
    .unwrap();
    assert_eq!(ended, Ended::TimedOut);
    assert!(*freed.lock().unwrap());
}

#[test]
fn the_slot_is_claimed_before_its_directory_is_made_and_freed_after_the_command() {
    let (code, events) = steps_run(true, Ok(vec!["X=1".into()]), false, "test \"$X\" = 1");
    assert_eq!(code, 0);
    assert_eq!(events, ["claim", "env", "started", "free"]);
}

#[test]
fn the_command_sees_no_fiber_session_but_the_slot_env_and_other_variables() {
    let (code, _) = steps_run_in(
        &mut caller_command(),
        Claimed::Taken,
        Ok(vec!["X=1".into()]),
        false,
    );
    assert_eq!(code, 0);
}

#[test]
fn a_check_env_entry_does_not_bring_a_fiber_session_variable_back() {
    let env = vec![
        "X=1".to_string(),
        "FIBER_SESSION_ID=collision".to_string(),
        "FIBER_HUB_SESSION=collision".to_string(),
    ];
    let (code, _) = steps_run_in(&mut caller_command(), Claimed::Taken, Ok(env), false);
    assert_eq!(code, 0);
}

#[test]
fn a_copy_back_that_cannot_name_itself_fails_the_build_and_frees_the_slot() {
    let root = crate::testing::TempDir::new("slot", "unnamed-copy");
    let lane = copy_lane(&root);
    let worktrees = root.join("worktrees");
    let mut paths = SlotPaths::new(&worktrees, Path::new("o/r"), 1);
    paths.make(None).unwrap();
    let copy = copy::SlotCopy::prepare(&lane, &paths.slot_dir, true).unwrap();
    std::fs::write(paths.slot_dir.join("src/sub/f.txt"), "built\n").unwrap();
    std::fs::write(paths.slot_dir.join("src/sub/new.txt"), "new\n").unwrap();
    slots::mark_group(&paths.slot_dir, 4242, "j").unwrap();
    let hold = copy::Hold::default();
    hold.set(Some(copy));

    hold.copy_back(|| {
        enter_copy_back_naming(&paths, Some(4242), "j", |_| {
            Err(std::io::Error::other("no identity"))
        })
    });

    assert_eq!(hold.code(0), 1);
    assert_eq!(
        std::fs::read_to_string(lane.join("sub/f.txt")).unwrap(),
        "plain\n"
    );
    assert!(!lane.join("sub/new.txt").exists());
    assert!(
        slots::lock_slot(&paths.cache, 1, Duration::ZERO)
            .unwrap()
            .is_some()
    );
}

#[test]
fn a_guard_that_cannot_be_recorded_claims_nothing_runs_nothing_and_frees() {
    let events = std::cell::RefCell::new(Vec::new());
    let note = |event: &str| events.borrow_mut().push(event.to_string());
    let (_gone, rx) = mpsc::channel::<()>();
    let dir = crate::testing::TempDir::new("slot", "unrecorded-guard");
    let ran = dir.join("ran");
    let mut command = Process::new("sh");
    command.args(["-c", &format!("touch {}", ran.display())]);
    // The worktrees root is a file, so `.guards` cannot be made under it.
    std::fs::write(dir.join("root"), "").unwrap();
    let root = Ok(dir.join("root"));
    let code = run_guarded(
        &mut command,
        None,
        &rx,
        &Steps {
            record: &|| record_guard(&root, "job.slot.1-1", &[1]),
            claim: &|| {
                note("claim");
                Claimed::Taken
            },
            env: &|| {
                note("env");
                Ok(vec![])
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
    assert_eq!(code, 1);
    assert_eq!(*events.borrow(), ["free"]);
    assert!(!ran.exists());
}

/// Through the guard's own steps, as `guard_with` wires them: the tree is
/// recorded in the slot's target directory after a command that passed, or
/// that failed and left the files as they were.
#[test]
fn the_guard_records_the_tree_built_unless_the_command_was_killed() {
    for slot_copy in [false, true] {
        let root = crate::testing::TempDir::new("slot", "tree-guard");
        let lane = copy_lane(&root);
        let record = root
            .join("worktrees/.cache/o/r/slot-1/target")
            .join(build_tree::RECORD);
        let run = |script: &str| {
            let taken = serde_json::json!({
                "repo": "o/r", "slot": 1,
                "job_build_dir": if slot_copy { "slot_copy" } else { "slot" },
                "check_env": ["CARGO_TARGET_DIR={slot_dir}/target"],
                "copy_back": false,
            });
            let to_record = std::cell::RefCell::new(None);
            let hold = copy::Hold::default();
            let (_gone, rx) = mpsc::channel::<()>();
            let mut command = Process::new("sh");
            command.args(["-c", script]);
            command.current_dir(&lane);
            run_guarded(
                &mut command,
                None,
                &rx,
                &Steps {
                    record: &|| true,
                    claim: &|| Claimed::Taken,
                    env: &|| {
                        let (env, made, _) = slot_env(&taken, &lane)?;
                        to_record.replace(tree_to_record(&env, made.as_ref(), &lane));
                        hold.set(made);
                        Ok(env)
                    },
                    dir: &|| hold.dir(&lane),
                    started: &|_| true,
                    ended: &|| {},
                    built: &|code| record_built(to_record.borrow().as_ref(), code),
                    free: &|| {
                        hold.copy_back(|| Ok::<_, String>(()));
                    },
                    late: &|| false,
                },
            )
        };
        assert_eq!(run("exit 3"), 3);
        assert!(
            record.exists(),
            "a failed command records (copy {slot_copy})"
        );
        assert_eq!(run("kill -9 $$"), 1);
        assert!(
            !record.exists(),
            "a killed command records none (copy {slot_copy})"
        );
        assert_eq!(run("echo y >> sub/f.txt; exit 3"), 3);
        assert!(
            !record.exists(),
            "edited while failing records none (copy {slot_copy})"
        );
        assert_eq!(run("true"), 0);
        assert!(record.exists(), "a pass records (copy {slot_copy})");
        let before = std::fs::read_to_string(&record).unwrap();
        // A command that edits the sources it builds still records the
        // tree it began with (D-1171-2): the next run at that head keeps
        // the build.
        assert_eq!(run("echo x >> sub/f.txt"), 0);
        assert_eq!(
            std::fs::read_to_string(&record).unwrap(),
            before,
            "the tree recorded is the one the run began with (copy {slot_copy})"
        );
    }
}

/// Two lanes whose one workspace crate differs, the second's source older
/// than the first's build, built in turn through the guard into the
/// slot's one target directory: each links its own source, in `slot` and
/// `slot_copy` alike. Without the clean before the build the second
/// links the first's crate.
#[test]
fn two_lanes_built_in_turn_through_the_guard_each_link_their_own_source() {
    use crate::ports::job_runner::build_tree::tests as trees;
    for (mode, shared) in [
        ("slot", false),
        ("slot_copy", false),
        ("slot", true),
        ("slot_copy", true),
    ] {
        let mode = if shared {
            format!("{mode} shared")
        } else {
            mode.to_string()
        };
        let job_dir = mode.trim_end_matches(" shared").to_string();
        let root = crate::testing::TempDir::new("slot", "cross-tree");
        let (one, two) = (
            root.join("worktrees/o/r/t-1"),
            root.join("worktrees/o/r/t-2"),
        );
        // `shared`: the binary prints what its workspace library crate
        // `shared`, one name and version in both trees, says.
        let make = |dir: &Path, says: &str| {
            if shared {
                trees::shared_tree(dir, says);
            } else {
                trees::tree(dir, says, None);
            }
        };
        let age = |dir: &Path| {
            trees::age(&dir.join("src/main.rs"));
            if shared {
                trees::age(&dir.join("shared/src/lib.rs"));
            }
        };
        make(&one, "A");
        make(&two, "B");
        age(&two);
        let run = |lane: &Path, said: &Path| {
            let taken = serde_json::json!({
                "repo": "o/r", "slot": 1, "job_build_dir": job_dir,
                "check_env": ["CARGO_TARGET_DIR={slot_dir}/target"], "copy_back": false,
            });
            let script = format!(
                "RUSTC_WRAPPER= CARGO_BUILD_RUSTC_WRAPPER= cargo run -q --offline > '{}'",
                said.display()
            );
            let to_record = std::cell::RefCell::new(None);
            let hold = copy::Hold::default();
            let (_gone, rx) = mpsc::channel::<()>();
            let mut command = crate::testing::toolchain_command("sh");
            command.args(["-c", &script]).current_dir(lane);
            let code = run_guarded(
                &mut command,
                None,
                &rx,
                &Steps {
                    record: &|| true,
                    claim: &|| Claimed::Taken,
                    env: &|| {
                        let (env, made, _) = slot_env(&taken, lane)?;
                        to_record.replace(tree_to_record(&env, made.as_ref(), lane));
                        hold.set(made);
                        Ok(env)
                    },
                    dir: &|| hold.dir(lane),
                    started: &|_| true,
                    ended: &|| {},
                    built: &|code| record_built(to_record.borrow().as_ref(), code),
                    free: &|| {
                        hold.copy_back(|| Ok::<_, String>(()));
                    },
                    late: &|| false,
                },
            );
            assert_eq!(code, 0, "{mode}");
            std::fs::read_to_string(said).unwrap().trim().to_string()
        };
        assert_eq!(run(&one, &root.join("said-1")), "A", "{mode}");
        assert_eq!(
            run(&two, &root.join("said-2")),
            "B",
            "{mode}: linked the other tree's crate"
        );
        age(&one);
        assert_eq!(
            run(&one, &root.join("said-3")),
            "A",
            "{mode}: linked the other tree's crate"
        );
    }
}

#[test]
fn under_slot_copy_the_command_runs_in_the_copy_and_its_changes_come_back_before_the_free() {
    let root = crate::testing::TempDir::new("slot", "copy-guard");
    let lane = copy_lane(&root);
    let slot_dir = root.join("worktrees/.cache/o/r/slot-1");
    let script = "pwd > here.txt; echo \"$GIT_OPTIONAL_LOCKS $WARM\" > env.txt; \
                      echo formatted > f.txt";
    let (code, events) = copy_run(&lane, true, script);
    assert_eq!(code, 0);
    // The rewrite is in the worktree when the slot frees.
    assert_eq!(events, ["free formatted"]);
    let read = |path: &str| std::fs::read_to_string(lane.join(path)).unwrap();
    let here = read("sub/here.txt");
    let here = std::fs::canonicalize(here.trim()).unwrap();
    assert_eq!(
        here,
        std::fs::canonicalize(slot_dir.join("src/sub")).unwrap()
    );
    assert_eq!(
        read("sub/env.txt").trim(),
        format!("0 {}/warm", slot_dir.display())
    );
    assert!(slot_dir.join("src/.git").is_file());
}

#[test]
fn under_slot_copy_a_reviewer_s_changes_stay_in_the_copy() {
    let root = crate::testing::TempDir::new("slot", "copy-guard-reviewer");
    let lane = copy_lane(&root);
    let (code, events) = copy_run(&lane, false, "echo rewritten > f.txt");
    assert_eq!(code, 0);
    assert_eq!(events, ["free plain"]);
}

#[test]
fn a_command_whose_changes_cannot_be_copied_back_does_not_succeed_and_the_slot_frees() {
    let root = crate::testing::TempDir::new("slot", "copy-guard-failing");
    let lane = copy_lane(&root);
    let script = format!(
        "echo made > made.txt; rm -rf {0}; touch {0}",
        lane.display()
    );
    let (code, events) = copy_run(&lane, true, &script);
    assert_eq!(code, 1);
    assert_eq!(events.len(), 1, "the slot is freed once");
}

#[test]
fn a_guard_with_no_worktrees_root_is_not_recorded() {
    let root = Err("run yard slot run inside the lane's worktree".to_string());
    assert!(!record_guard(&root, "job.slot.1-1", &[1]));
}

/// A role session's guard is told no repo: it records in the folder its
/// runner names, whether or not it was run inside a git checkout (which
/// would give a worktrees root), and nowhere when no folder is named.
#[test]
fn a_role_session_s_guard_records_in_its_runner_s_folder_only() {
    let state = crate::testing::TempDir::new("slot", "role-guard");
    let checkout = || Ok(PathBuf::from("/checkout/worktrees"));
    let outside = || Err(CliError::Usage("not in a checkout".to_string()));
    let named = || Some(state.to_path_buf());

    let inside = guard_root("", named(), checkout);
    assert_eq!(inside, Ok(state.to_path_buf()));
    assert_eq!(guard_root("", named(), outside), Ok(state.to_path_buf()));
    assert!(record_guard(&inside, "job.slot.1-1", &[1]));
    assert!(state.join(".guards/job.slot.1-1").is_file());

    assert!(guard_root("", None, checkout).is_err());
    assert_eq!(
        guard_root("widgets", named(), checkout),
        Ok(PathBuf::from("/checkout/worktrees"))
    );
}

#[test]
fn a_slot_that_was_given_back_makes_no_directory_and_runs_nothing() {
    let (code, events) = steps_run(false, Ok(vec![]), false, "exit 0");
    assert_eq!(code, 1);
    assert_eq!(events, ["claim"]);
}

#[test]
fn a_directory_that_cannot_be_made_frees_the_slot_and_runs_nothing() {
    let error = CliError::Usage("no space".to_string());
    let (code, events) = steps_run(true, Err(error), false, "exit 0");
    assert_eq!(code, 1);
    assert_eq!(events, ["claim", "env", "free"]);
}

#[test]
fn a_caller_that_died_while_the_directory_was_made_runs_nothing_and_frees() {
    let (code, events) = steps_run(true, Ok(vec![]), true, "exit 0");
    assert_eq!(code, EXIT_CALLER_GONE);
    assert_eq!(events, ["claim", "env", "free"]);
}

#[test]
fn the_command_reads_the_stdin_it_is_given() {
    let dir = crate::testing::TempDir::new("slot", "stdin");
    std::fs::write(dir.join("in"), "data\n").unwrap();
    let (_gone, caller_gone) = mpsc::channel::<()>();
    let mut command = Process::new("sh");
    command
        .args(["-c", "read x; test \"$x\" = data"])
        .stdin(std::fs::File::open(dir.join("in")).unwrap());
    let ended = guard(&mut command, None, &caller_gone, |_| true, || {}).unwrap();
    assert_eq!(ended, Ended::Exited(0));
}

#[test]
fn the_command_s_group_is_told_once_it_runs_and_before_the_slot_frees() {
    let (_gone, caller_gone) = mpsc::channel::<()>();
    let mut command = Process::new("sh");
    command.args(["-c", "echo $$"]);
    command.stdout(Stdio::null());
    let told = Arc::new(Mutex::new(Vec::new()));
    let (at_start, at_free) = (told.clone(), told.clone());
    guard(
        &mut command,
        None,
        &caller_gone,
        |group| {
            at_start
                .lock()
                .unwrap()
                .push(format!("group {}", group > 0));
            true
        },
        || at_free.lock().unwrap().push("free".to_string()),
    )
    .unwrap();
    assert_eq!(*told.lock().unwrap(), ["group true", "free"]);
}

/// The run's end is told while the command's group still has a member (its
/// exited leader, not yet reaped, or a killed one), and before the slot
/// frees: the guard publishes its copy-back then, so no tick finds the
/// group empty and the guard not yet copying (t-848).
#[test]
fn the_end_of_the_run_is_told_before_the_group_is_gone_and_before_the_slot_frees() {
    for (script, timeout) in [
        ("exit 0", None),
        ("sleep 300", Some(Duration::from_millis(100))),
    ] {
        let (_gone, caller_gone) = mpsc::channel::<()>();
        let mut command = Process::new("sh");
        command.args(["-c", script]);
        let group = Arc::new(std::sync::atomic::AtomicI32::new(0));
        let told = Arc::new(Mutex::new(Vec::new()));
        let (at_start, at_end, at_free) = (group.clone(), told.clone(), told.clone());
        let seen = group.clone();
        guard_with(
            &mut command,
            timeout,
            &caller_gone,
            |id| {
                at_start.store(id, std::sync::atomic::Ordering::SeqCst);
                true
            },
            || {
                let id = seen.load(std::sync::atomic::Ordering::SeqCst);
                // An exited leader that is not reaped still counts: macOS
                // does not show it to kill(2), waitid(2) does.
                let counts = alive(id) || leader_exited(id).unwrap_or(false);
                at_end
                    .lock()
                    .unwrap()
                    .push(format!("ended, command counted {counts}"));
            },
            |_| at_free.lock().unwrap().push("free".to_string()),
        )
        .unwrap();
        assert_eq!(
            *told.lock().unwrap(),
            ["ended, command counted true", "free"],
            "{script}"
        );
    }
}

#[test]
fn a_command_whose_group_cannot_be_recorded_is_killed_and_the_run_fails() {
    let dir = crate::testing::TempDir::new("slot", "unrecorded");
    let pid_file = dir.join("pid");
    let (_gone, caller_gone) = mpsc::channel::<()>();
    let mut command = Process::new("sh");
    command.args([
        "-c",
        &format!("echo $$ > {}; sleep 300", pid_file.display()),
    ]);
    let told = Arc::new(Mutex::new(Vec::new()));
    let (at_start, at_free) = (told.clone(), told.clone());
    let started = pid_file.clone();
    let ended = guard(
        &mut command,
        None,
        &caller_gone,
        |group| {
            // Refused only once the command runs, so there is a group to kill.
            while pid_in(&started).is_none() {
                std::thread::sleep(Duration::from_millis(10));
            }
            at_start
                .lock()
                .unwrap()
                .push(format!("group {}", group > 0));
            false
        },
        || {
            // Nothing of the group is left when the slot frees.
            let gone = !alive(pid_in(&pid_file).unwrap());
            at_free
                .lock()
                .unwrap()
                .push(format!("free, group gone {gone}"));
        },
    );
    assert!(ended.is_err());
    assert_eq!(
        *told.lock().unwrap(),
        ["group true", "free, group gone true"]
    );
}

#[test]
fn a_registration_that_yardd_never_answers_counts_as_not_recorded() {
    let (hold, held) = mpsc::channel::<()>();
    let recorded = within(Duration::from_millis(50), move || {
        // Waits on a channel that only closes when the test ends.
        let _ = held.recv();
        true
    });
    assert!(!recorded);
    assert!(within(Duration::from_secs(60), || true));
    drop(hold);
}

#[test]
fn a_command_that_exits_frees_with_its_code() {
    let (_gone, caller_gone) = mpsc::channel::<()>();
    let mut command = Process::new("sh");
    command.args(["-c", "exit 3"]);
    let ended = guard(&mut command, None, &caller_gone, |_| true, || {}).unwrap();
    assert_eq!(ended, Ended::Exited(3));
}
