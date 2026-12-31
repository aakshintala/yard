//! The briefs of repair and merge jobs: the failed tests, the check's log
//! and the conflicted merge.

use super::*;

#[test]
fn a_repair_brief_names_the_failed_tests_and_quotes_the_last_200_lines_of_the_check() {
    let setup = Setup::new("repair");
    let log = setup.root.join("state/t-3-check-1-1/stdout");
    let lines: Vec<String> = (1..=250).map(|n| format!("line {n}")).collect();
    let key = "ghs_abcdefghijklmnopqrstuvwxyz1234567890";
    let mut config = setup.config();
    config.check = format!(
        "printf '%s\\n' '{}'; printf 'example FAILED: ghs_'; printf 'abcdefghijklmnopqrstuvwxyz1234567890\\n'; exit 1",
        lines.join("\n")
    );
    let check_runner = LiveJobRunner::new(config);
    let check = check_runner
        .start("t-3-check-1-1", &setup.spec(JobKind::Check))
        .unwrap();
    assert_eq!(
        check_runner.wait_for(&check, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
    let saved = fs::read_to_string(&log).unwrap();
    assert!(!saved.contains(key), "{saved}");
    assert!(
        saved.starts_with(&format!(
            "{}\nexample FAILED: [secret removed]\n",
            lines.join("\n")
        )),
        "{saved}"
    );
    // Supervisor cleanup can append diagnostics after the command's output.
    // Use a known log with one such note so the tail boundary is independent
    // of diagnostics the real check happened to produce on this host.
    fs::write(
        &log,
        format!(
            "{}\nexample FAILED: [secret removed]\n\nyard: cleanup diagnostic\n",
            lines.join("\n")
        ),
    )
    .unwrap();
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        repair: Some(CheckFailure {
            tests: vec!["widgets::holds_three".to_string()],
            log: log.display().to_string(),
            running: None,
        }),
        ..setup.spec(JobKind::Build)
    };
    let runner = setup.runner();
    runner.start("t-3-build-1-1", &spec).unwrap();

    let prompt = fs::read_to_string(setup.root.join("state/t-3-build-1-1/prompt.md")).unwrap();
    assert!(prompt.contains("## The local check failed"));
    assert!(prompt.contains("- `widgets::holds_three`\n"));
    assert!(
        prompt.contains("line 54\n") && prompt.contains("line 250"),
        "saved check log:\n{saved}\nrepair brief:\n{prompt}"
    );
    assert!(!prompt.contains("line 53\n"));
    assert!(prompt.contains("yard: cleanup diagnostic"));
    assert!(
        prompt.contains("example FAILED: [secret removed]"),
        "{prompt}"
    );
    assert!(!prompt.contains(key), "{prompt}");
    // Previously saved logs are protected on read without being rewritten.
    fs::write(&log, format!("old example FAILED: {key}\n")).unwrap();
    let old = runner.prepare(&spec).unwrap().prompt.unwrap();
    assert!(
        old.contains("old example FAILED: [secret removed]"),
        "{old}"
    );
    assert!(!old.contains(key), "{old}");
    assert!(fs::read_to_string(&log).unwrap().contains(key));
    assert!(prompt.contains(&format!("`{}`", log.display())));
    // The failure follows the ticket; the rules for repairing it are static
    // text before the ticket (t-1079).
    assert!(prompt.find("## The local check failed") > prompt.find("## Ticket"));
    assert!(prompt.find("## Repairing the local check") < prompt.find("## Ticket"));
    assert!(!prompt.contains("{{"));
}

/// t-1534: a repair with no failed check to show keeps the repair's rules
/// and has no failure section.
#[test]
fn a_repair_brief_with_no_failed_check_has_no_failure_section() {
    let setup = Setup::new("repair-none");
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        repair: Some(CheckFailure {
            tests: Vec::new(),
            log: String::new(),
            running: None,
        }),
        ..setup.spec(JobKind::Build)
    };
    let runner = setup.runner();
    runner.start("t-3-build-1-1", &spec).unwrap();

    let prompt = fs::read_to_string(setup.root.join("state/t-3-build-1-1/prompt.md")).unwrap();
    assert!(prompt.contains("## Repairing the local check"), "{prompt}");
    assert!(!prompt.contains("## The local check failed"), "{prompt}");
}

/// A failed scan's own lines are all in the brief, however many it printed
/// and however much other output follows them (t-1531).
#[test]
fn a_repair_brief_carries_every_line_a_failed_scan_printed() {
    let setup = Setup::new("repair-scan");
    let log = setup.root.join("state/t-3-check-1-1/stdout");
    fs::create_dir_all(log.parent().unwrap()).unwrap();
    let findings: String = (1..=300)
        .map(|n| format!("tests/widget.rs:{n}: finding\n"))
        .collect();
    let after: String = (1..=250).map(|n| format!("later {n}\n")).collect();
    fs::write(
        &log,
        format!(
            "local-check: repo-checks: sh yard/scripts/repo-checks.sh\n{findings}\
             repo-checks.sh: hermetic: FAILED (exit 1), 0.42 s\n\
             repo-checks.sh: failed: scan:hermetic\n{after}"
        ),
    )
    .unwrap();
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        repair: Some(CheckFailure {
            tests: vec!["scan:hermetic".to_string()],
            log: log.display().to_string(),
            running: None,
        }),
        ..setup.spec(JobKind::Build)
    };
    setup.runner().start("t-3-build-1-1", &spec).unwrap();
    let prompt = fs::read_to_string(setup.root.join("state/t-3-build-1-1/prompt.md")).unwrap();
    assert!(prompt.contains(&findings));
}
/// The brief of a check killed at its timeout names the failed tests and
/// the ones still running at the kill; one that names neither says it was
/// killed, with the log's tail.
#[test]
fn a_repair_brief_for_a_timed_out_check_names_the_failed_and_the_still_running_tests() {
    let setup = Setup::new("repair-timeout");
    let log = setup.root.join("state/t-3-check-1-1/stdout");
    fs::create_dir_all(log.parent().unwrap()).unwrap();
    fs::write(
        &log,
        "test worker::b has been running for over 60 seconds\n",
    )
    .unwrap();
    let prompt = |key: &str, tests: &[&str], running: &[&str]| {
        let names = |names: &[&str]| names.iter().map(|name| name.to_string()).collect();
        let spec = JobSpec {
            models: None,
            head: None,
            token: None,
            repair: Some(CheckFailure {
                tests: names(tests),
                log: log.display().to_string(),
                running: Some(names(running)),
            }),
            ..setup.spec(JobKind::Build)
        };
        setup.runner().start(key, &spec).unwrap();
        fs::read_to_string(setup.root.join(format!("state/{key}/prompt.md"))).unwrap()
    };
    let named = prompt("t-3-build-1-1", &["worker::a"], &["worker::b"]);
    assert!(named.contains("- `worker::a`\n"), "{named}");
    assert!(
        named.contains(
            "- `worker::b`: still running when the check was killed at check_timeout_secs\n"
        ),
        "{named}"
    );
    let failed_only = prompt("t-3-build-1-3", &["worker::a"], &[]);
    assert!(failed_only.contains("- `worker::a`\n"), "{failed_only}");
    assert!(
        failed_only.contains(
            "- the check was killed at check_timeout_secs, and its log names no test as still running\n"
        ),
        "{failed_only}"
    );
    let none = prompt("t-3-build-1-2", &[], &[]);
    assert!(
        none.contains("the check was killed at check_timeout_secs"),
        "{none}"
    );
    assert!(none.contains("has been running for over 60 seconds"));
}

#[test]
fn a_fix_job_sent_a_conflicted_merge_gets_the_merge_brief_with_main_and_the_files() {
    let setup = Setup::new("merge");
    let mut spec = JobSpec {
        models: None,
        head: None,
        token: None,
        conflict: Some(MergeConflict {
            main: CommitSha("abc123".to_string()),
            files: vec!["src/lib.rs".to_string(), "README.md".to_string()],
            generated: Vec::new(),
        }),
        ..setup.spec(JobKind::Fix)
    };
    spec.brief.push_str("\n\n## The pre-merge branch\n\nThe pre-merge head has not passed yard's check. No reviews are recorded since the last review reset.");
    let mut config = setup.config();
    let builder = config.models[&(JobKind::Build, Tier::Normal)].clone();
    config.models.insert((JobKind::Fix, Tier::Normal), builder);
    let runner = LiveJobRunner::new(config);
    runner.start("t-3-fix-1-1", &spec).unwrap();

    let prompt = fs::read_to_string(setup.root.join("state/t-3-fix-1-1/prompt.md")).unwrap();
    assert!(
        prompt.contains("# Finish the merge of main into a ticket's branch\n"),
        "{prompt}"
    );
    assert!(prompt.contains("Main is at abc123."));
    assert!(prompt.contains("- `src/lib.rs`\n- `README.md`\n"));
    assert!(prompt.contains("## Ticket t-3\n"), "{prompt}");
    assert!(prompt.contains("The pre-merge head has not passed yard's check."));
    assert!(prompt.contains("No reviews are recorded since the last review reset."));
    spec.brief = "## The pre-merge branch\n\nThe pre-merge head passed yard's check. Reviews are recorded since the last review reset; do not use the unfinished-work exception.".to_string();
    let reviewed = runner.prepare(&spec).unwrap().prompt.unwrap();
    assert!(reviewed.contains("The pre-merge head passed yard's check."));
    assert!(reviewed.contains("do not use the unfinished-work exception."));
    assert!(!reviewed.contains("The pre-merge head has not passed yard's check."));
    assert!(!prompt.contains("Fix review findings"));
    assert!(!prompt.contains("{{"));
}

#[test]
fn the_review_of_a_merge_resolution_gets_the_merge_review_brief_with_its_section() {
    let setup = Setup::new("review-merge");
    let section =
        "This branch (t-3): Widget\n\n- `src/lib.rs`: main moves\n\n```diff\n+{{brief}}\n```";
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        merge_review: Some(section.to_string()),
        ..setup.spec(JobKind::Review)
    };
    let runner = LiveJobRunner::new(setup.config());
    runner.start("t-3-review-1-1", &spec).unwrap();

    let prompt = fs::read_to_string(setup.root.join("state/t-3-review-1-1/prompt.md")).unwrap();
    assert!(
        prompt.contains("# Review the merge of main into a ticket's branch\n"),
        "{prompt}"
    );
    assert!(prompt.contains("this is how a conflict with the base branch was resolved"));
    // The section as given: a placeholder quoted in its diff is left alone.
    assert!(prompt.contains(section), "{prompt}");
    assert!(prompt.contains("yard job end"));
}

/// The form the merge review brief shows must be one `yard job end` takes:
/// a reviewer who copies it records its blocking finding and its note
/// instead of being refused.
#[test]
fn the_merge_review_brief_example_is_a_form_job_end_takes() {
    let brief = fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs/review-merge.md"),
    )
    .unwrap();
    assert!(brief.contains("`spec_gap`") && brief.contains("`UNDECIDED:`"));
    let example = brief
        .split("```json\n")
        .nth(1)
        .and_then(|rest| rest.split("\n```").next())
        .unwrap();
    let form: serde_json::Value = serde_json::from_str(example).unwrap();
    let output = crate::store::reviewer_forms::review_output(&form).unwrap();
    let JobOutput::Review {
        findings, notes, ..
    } = output
    else {
        panic!("{output:?}")
    };
    assert_eq!((findings.len(), notes.len()), (1, 1));
}

/// The log a repair brief quotes comes from the store, where a worker's
/// `finished` put it: `yardd` reads it only inside its own job dirs, so a
/// worker cannot have a key or the store read back to it in a prompt.
#[test]
fn a_repair_brief_never_quotes_a_log_outside_the_job_dirs() {
    let setup = Setup::new("repair-outside");
    let secret = setup.root.join("app-key.pem");
    fs::write(&secret, "SECRET\n").unwrap();
    let jobs = setup.root.join("state/t-3-check-1-1");
    fs::create_dir_all(&jobs).unwrap();
    let link = jobs.join("stdout");
    std::os::unix::fs::symlink(&secret, &link).unwrap();
    let dotted = jobs.join("../../app-key.pem");
    let runner = setup.runner();
    for (n, log) in [&secret, &link, &dotted].into_iter().enumerate() {
        let spec = JobSpec {
            models: None,
            head: None,
            token: None,
            repair: Some(CheckFailure {
                tests: vec!["widgets::holds_three".to_string()],
                log: log.display().to_string(),
                running: None,
            }),
            ..setup.spec(JobKind::Build)
        };
        let order = runner.prepare(&spec).unwrap();
        let prompt = order.prompt.unwrap();
        assert!(!prompt.contains("SECRET"), "{log:?}: {prompt}");
        assert!(prompt.contains("outside yard's job dirs"), "{n}: {prompt}");
        assert!(prompt.contains(NO_CHECK_LOG), "{n}: {prompt}");
        assert!(prompt.contains("- `widgets::holds_three`\n"));
    }
}

/// The host's half of a repair on another host: the log that came with the
/// order is written into the job's dir, and the brief names it there.
#[test]
fn a_repair_sent_a_check_log_reads_it_at_the_path_its_brief_gives() {
    let setup = Setup::new("repair-sent-log");
    let runner = setup.runner();
    let mut order = runner.prepare(&setup.spec(JobKind::Build)).unwrap();
    order.prompt = Some(format!("## The local check failed\n\n{UNSENT_CHECK_LOG}"));
    order.check_log = Some("why it failed\n".to_string());
    runner.write_order("t-3-build-2-2", &order).unwrap();

    let dir = setup.root.join("state/t-3-build-2-2");
    let prompt = fs::read_to_string(dir.join("prompt.md")).unwrap();
    let path = dir.join(CHECK_LOG);
    assert!(
        prompt.contains(&check_log_line(path.to_str().unwrap())),
        "{prompt}"
    );
    assert_eq!(fs::read_to_string(path).unwrap(), "why it failed\n");
}

/// t-3306: a `fix_ci` job's whole logs are written beside it, and its brief
/// names the file.
#[test]
fn a_fix_ci_jobs_whole_logs_are_a_file_its_brief_names() {
    let setup = Setup::new("ci-log");
    let runner = setup.runner();
    let mut spec = setup.spec(JobKind::Build);
    spec.brief = UNSENT_CHECK_LOG.to_string();
    spec.lane.ci_log = Some("the whole log\n".to_string());
    let order = runner.prepare(&spec).unwrap();
    runner.write_order("t-3-fix-2-2", &order).unwrap();

    let dir = setup.root.join("state/t-3-fix-2-2");
    let prompt = fs::read_to_string(dir.join("prompt.md")).unwrap();
    let path = dir.join(CHECK_LOG);
    assert!(
        prompt.contains(&check_log_line(path.to_str().unwrap())),
        "{prompt}"
    );
    assert_eq!(fs::read_to_string(path).unwrap(), "the whole log\n");
}

#[test]
fn a_repair_on_yardds_host_is_given_the_checks_own_log() {
    let setup = Setup::new("repair-own-log");
    let log = setup.root.join("state/t-3-check-1-1/stdout");
    fs::create_dir_all(log.parent().unwrap()).unwrap();
    fs::write(&log, "why it failed\n").unwrap();
    let path = log.display().to_string();
    let spec = JobSpec {
        repair: Some(CheckFailure {
            tests: Vec::new(),
            log: path.clone(),
            running: None,
        }),
        ..setup.spec(JobKind::Build)
    };
    let order = setup.runner().prepare(&spec).unwrap();
    let prompt = order.prompt.unwrap();
    assert!(prompt.contains(&check_log_line(&path)), "{prompt}");
    assert_eq!(order.check_log, None);
}

#[test]
fn a_repair_is_not_named_a_log_that_cannot_be_opened() {
    use std::os::unix::fs::PermissionsExt;
    let setup = Setup::new("repair-closed-log");
    let log = setup.root.join("state/t-3-check-1-1/stdout");
    fs::create_dir_all(log.parent().unwrap()).unwrap();
    fs::write(&log, "why it failed\n").unwrap();
    fs::set_permissions(&log, fs::Permissions::from_mode(0o000)).unwrap();
    let path = log.display().to_string();
    let spec = JobSpec {
        repair: Some(CheckFailure {
            tests: vec!["x".to_string()],
            log: path.clone(),
            running: None,
        }),
        ..setup.spec(JobKind::Build)
    };
    // Under `sudo`, as CI also runs this, `yardd` reads its briefs from a
    // copy it owns: the checkout's parents may be closed to other users.
    let mut config = setup.config();
    let briefs = setup.root.join("briefs");
    fs::create_dir_all(&briefs).unwrap();
    for entry in fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs")).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_file() {
            fs::copy(entry.path(), briefs.join(entry.file_name())).unwrap();
        }
    }
    config.briefs = briefs.into();
    let runner = LiveJobRunner::new(config);
    let prompt = std::thread::scope(|scope| {
        let closed = scope.spawn(|| {
            obey_file_modes();
            assert!(fs::File::open(&log).is_err(), "the log still opens");
            runner.prepare(&spec).unwrap().prompt.unwrap()
        });
        closed.join().unwrap()
    });
    assert!(prompt.contains(NO_CHECK_LOG), "{prompt}");
    assert!(!prompt.contains(&check_log_line(&path)), "{prompt}");
}

/// Makes file modes stop this thread even as root, by giving up the two
/// capabilities that pass over them. Linux keeps capabilities per thread.
fn obey_file_modes() {
    #[cfg(target_os = "linux")]
    {
        // _LINUX_CAPABILITY_VERSION_3 and this thread; then two
        // {effective, permitted, inheritable} sets.
        let mut header: [u32; 2] = [0x2008_0522, 0];
        let mut sets = [[0u32; 3]; 2];
        // SAFETY: both point at buffers of the sizes this version reads and writes.
        let got =
            unsafe { libc::syscall(libc::SYS_capget, header.as_mut_ptr(), sets.as_mut_ptr()) };
        assert_eq!(got, 0, "capget: {}", std::io::Error::last_os_error());
        // CAP_DAC_OVERRIDE is bit 1, CAP_DAC_READ_SEARCH bit 2.
        sets[0][0] &= !((1 << 1) | (1 << 2));
        // SAFETY: as above.
        let set = unsafe { libc::syscall(libc::SYS_capset, header.as_mut_ptr(), sets.as_ptr()) };
        assert_eq!(set, 0, "capset: {}", std::io::Error::last_os_error());
    }
}
