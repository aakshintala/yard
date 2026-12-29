//! Slot runner caller tests; edit when caller behavior changes.

use super::*;

#[test]
fn staged_executable_keeps_the_original_and_is_private_and_removed() {
    use std::os::unix::fs::PermissionsExt;
    let root = crate::testing::TempDir::new("slot", "staged-executable");
    let source = root.join("source");
    std::fs::write(&source, "#!/bin/sh\nexit 0\n").unwrap();
    let staged = StagedExecutable::copy(&source).unwrap();
    let path = staged.path();
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o700
    );
    std::fs::write(&source, "#!/bin/sh\nexit 42\n").unwrap();
    assert!(Process::new(&path).status().unwrap().success());
    let dir = path.parent().unwrap().to_path_buf();
    drop(staged);
    assert!(!path.exists());
    assert!(!dir.exists());
}

/// D-646-1: with every take answered "held", `run` stops asking at the
/// cap and answers 75, having asked each take to wait no longer than
/// what was left. The clock is the test's: each ask advances it.
#[test]
fn a_slot_run_with_every_slot_held_answers_75_at_its_cap() {
    let base = Instant::now();
    let at = std::cell::Cell::new(Duration::ZERO);
    let clock = || base + at.get();
    let mut runs = Vec::new();
    let mut waits = Vec::new();
    let mut recorded = false;
    let mut ask = |command: Command, _: String, _: Option<Duration>| {
        if let Command::Build(BuildCommand::Slot {
            command: SlotCommand::Waited { job, cause },
        }) = &command
        {
            assert_eq!(job, "job");
            assert_eq!(cause, "full");
            recorded = true;
            return Ok(Output {
                value: serde_json::json!({ "recorded": true }),
                text: String::new(),
                code: 0,
                raw: false,
                notes: Vec::new(),
            });
        }
        let Command::Build(BuildCommand::Slot {
            command: SlotCommand::Take { wait_ms, run, .. },
        }) = command
        else {
            panic!("asked {command:?}");
        };
        runs.push(run.unwrap());
        waits.push(wait_ms.unwrap());
        at.set(at.get() + Duration::from_millis(wait_ms.unwrap().min(400)));
        Ok(Output {
            value: serde_json::json!({ "held": "full", "why": "both slots are held" }),
            text: String::new(),
            code: 0,
            raw: false,
            notes: Vec::new(),
        })
    };
    let output = run_with(
        "job",
        &["true".to_string()],
        1,
        None,
        &mut ask,
        &clock,
        &|_, _| {},
        None,
    )
    .unwrap();
    assert_eq!(output.code, 75);
    assert_eq!(output.value["held"], "full");
    assert!(recorded);
    assert_eq!(waits, [1000, 600, 200]);
    // Every ask of one run names it alike, so it keeps one place.
    assert!(runs.windows(2).all(|pair| pair[0] == pair[1]), "{runs:?}");
    assert_eq!(
        no_slot_line(1, "both slots are held"),
        "yard: no build slot within 1 s; the machine is fine, run the same command again \
             (still waiting: both slots are held)"
    );
}

/// t-1350: a proxy's 502 page while yardd restarts is no answer of
/// yardd's, so the take is asked again until the cap ends it with 75.
#[test]
fn a_proxy_502_page_is_asked_again_until_the_cap() {
    use std::io::{BufRead, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut reader = std::io::BufReader::new(stream.unwrap());
            let mut length = 0;
            let mut line = String::new();
            while reader.read_line(&mut line).unwrap() > 0 && line != "\r\n" {
                let lower = line.to_ascii_lowercase();
                if let Some(value) = lower.strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap();
                }
                line.clear();
            }
            reader.read_exact(&mut vec![0; length]).unwrap();
            let page = "<html>502 Bad Gateway</html>";
            let answer = format!(
                "HTTP/1.1 502 Bad Gateway\r\nContent-Length: {}\r\n\
                     Connection: close\r\n\r\n{page}",
                page.len()
            );
            reader.get_mut().write_all(answer.as_bytes()).unwrap();
        }
    });
    let mut ask = |command: Command, stdin: String, within: Option<Duration>| {
        let request = crate::service::server::Request {
            command,
            stdin,
            token: Some("t".to_string()),
        };
        crate::service::server::ask_url_within(&url, &request, within)
    };
    let output = run("job", &["true".to_string()], 1, None, &mut ask)
        .expect("the run ends at its cap, not at the first 502");
    assert_eq!(output.code, 75);
}

/// A timeout on full slots must be recorded with yardd for this job,
/// rather than being visible only in the CLI's exit status.
#[test]
fn a_full_slot_timeout_is_reported_to_yardd() {
    let base = Instant::now();
    let at = std::cell::Cell::new(Duration::ZERO);
    let clock = || base + at.get();
    let mut calls = 0;
    let mut ask = |command: Command, _: String, _: Option<Duration>| {
        calls += 1;
        if calls == 2 {
            assert!(matches!(command, Command::Build(BuildCommand::Slot {
                    command: SlotCommand::Waited { job, cause },
                }) if job == "job" && cause == "full"));
        }
        at.set(Duration::from_secs(1));
        Ok(Output {
            value: serde_json::json!({ "held": "full", "why": "both slots are held" }),
            text: String::new(),
            code: 0,
            raw: false,
            notes: Vec::new(),
        })
    };
    run_with(
        "job",
        &["true".to_string()],
        1,
        None,
        &mut ask,
        &clock,
        &|_, _| {},
        None,
    )
    .unwrap();
    assert!(calls > 1, "the full-slot timeout was not reported to yardd");
}

#[test]
fn a_failed_timeout_record_still_exits_75() {
    for transport_error in [false, true] {
        let base = Instant::now();
        let at = std::cell::Cell::new(Duration::ZERO);
        let mut calls = 0;
        let mut ask = |_: Command, _: String, _: Option<Duration>| {
            calls += 1;
            at.set(Duration::from_secs(1));
            if calls == 2 && transport_error {
                return Err(CliError::Service("record refused".to_string()));
            }
            Ok(Output {
                value: serde_json::json!({ "held": "full", "why": "both slots are held" }),
                text: "record refused".to_string(),
                code: if calls == 2 { 1 } else { 0 },
                raw: false,
                notes: Vec::new(),
            })
        };
        let output = run_with(
            "job",
            &["true".to_string()],
            1,
            None,
            &mut ask,
            &|| base + at.get(),
            &|_, _| {},
            None,
        )
        .unwrap();
        assert_eq!(output.code, 75);
        assert_eq!(calls, 2);
    }
}

/// A final take can be granted in the answer grace after the cap.
/// Giving that slot back must not lose the preceding structured cause.
#[test]
fn a_late_grant_records_the_last_held_cause_before_exiting_75() {
    for causes in [vec!["full"], vec!["full", "disk"]] {
        let base = Instant::now();
        let at = std::cell::Cell::new(Duration::ZERO);
        let mut takes = 0;
        let mut recorded = Vec::new();
        let given = std::cell::RefCell::new(Vec::new());
        let mut ask = |command: Command, _: String, _: Option<Duration>| {
            let value = match command {
                Command::Build(BuildCommand::Slot {
                    command: SlotCommand::Take { .. },
                }) => {
                    takes += 1;
                    if takes <= causes.len() {
                        at.set(Duration::from_millis(100 * takes as u64));
                        serde_json::json!({"held": causes[takes - 1], "why": "still held"})
                    } else {
                        at.set(Duration::from_secs(1) + ANSWER_GRACE);
                        serde_json::json!({"key": "late-slot", "slot": 1})
                    }
                }
                Command::Build(BuildCommand::Slot {
                    command: SlotCommand::Waited { job, cause },
                }) => {
                    assert_eq!(job, "job");
                    recorded.push(cause);
                    serde_json::json!({"recorded": true})
                }
                other => panic!("unexpected command: {other:?}"),
            };
            Ok(Output {
                value,
                text: String::new(),
                code: 0,
                raw: false,
                notes: Vec::new(),
            })
        };
        let output = run_with(
            "job",
            &["true".to_string()],
            1,
            None,
            &mut ask,
            &|| base + at.get(),
            &|key, _| given.borrow_mut().push(key.to_string()),
            None,
        )
        .unwrap();
        assert_eq!(output.code, 75);
        assert_eq!(*given.borrow(), ["late-slot"]);
        assert_eq!(takes, causes.len() + 1);
        assert_eq!(output.value["held"], *causes.last().unwrap());
        assert_eq!(recorded, [causes.last().unwrap().to_string()]);
    }
}

/// A take answered with a slot after the cap is given back, not run:
/// 75, whatever the give-back's first ask did.
#[test]
fn a_slot_that_comes_after_the_cap_is_freed_and_not_run() {
    let base = Instant::now();
    let at = std::cell::Cell::new(Duration::ZERO);
    let clock = || base + at.get();
    let given = std::cell::RefCell::new(Vec::new());
    let mut ask = |_: Command, _: String, _: Option<Duration>| {
        at.set(Duration::from_secs(5));
        Ok(Output {
            value: serde_json::json!({ "key": "k1", "slot": 0 }),
            text: String::new(),
            code: 0,
            raw: false,
            notes: Vec::new(),
        })
    };
    let give_back = |key: &str, exe: &Path| {
        assert!(exe.is_file(), "the late free needs the pinned executable");
        #[cfg(target_os = "macos")]
        assert_ne!(exe, std::env::current_exe().unwrap());
        given.borrow_mut().push(key.to_string());
    };
    let output = run_with(
        "job",
        &["true".to_string()],
        1,
        None,
        &mut ask,
        &clock,
        &give_back,
        None,
    )
    .unwrap();
    assert_eq!(output.code, 75);
    assert_eq!(*given.borrow(), ["k1"]);
}

/// A take yardd never answers ends at the cap with 75 and the line, not
/// as the error of the ask: and the ask was bounded by the cap.
#[test]
fn a_take_that_yardd_does_not_answer_ends_at_the_cap_with_75() {
    let base = Instant::now();
    let at = std::cell::Cell::new(Duration::ZERO);
    let clock = || base + at.get();
    let bound = std::cell::Cell::new(None);
    let mut ask = |_: Command, _: String, within: Option<Duration>| {
        bound.set(within);
        at.set(Duration::from_secs(5));
        Err(CliError::TimedOut("timed out".to_string()))
    };
    let output = run_with(
        "job",
        &["true".to_string()],
        1,
        None,
        &mut ask,
        &clock,
        &|_, _| {},
        None,
    )
    .unwrap();
    assert_eq!(output.code, 75);
    assert_eq!(bound.get(), Some(Duration::from_secs(1) + ANSWER_GRACE));
    // An error before the cap stays an error.
    let mut early =
        |_: Command, _: String, _: Option<Duration>| Err(CliError::Service("refused".to_string()));
    let early = run_with(
        "job",
        &["true".to_string()],
        100,
        None,
        &mut early,
        &clock,
        &|_, _| {},
        None,
    );
    assert!(matches!(early, Err(CliError::Service(_))));
}
