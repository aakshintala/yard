//! t-1350: a yardd that gives no answer before the command starts is asked
//! again until the cap, including during an unfinished deploy; other errors
//! it answers end the run.

use super::*;

/// One second of cap on a clock that each ask sets: with a millisecond left,
/// the pause before the next ask is that short.
const NEARLY: Duration = Duration::from_millis(999);

fn down() -> CliError {
    CliError::Unreachable("yardd is out of reach".into())
}

/// The run's end and its asks under a one-second cap, where ask `n` (from 1)
/// answers `answers(n)` with the clock at the time it gives.
fn run_capped(answers: impl Fn(u32) -> (Duration, CliError)) -> (Result<Output, CliError>, u32) {
    let base = Instant::now();
    let at = std::cell::Cell::new(Duration::ZERO);
    let mut asks = 0;
    let mut ask = |_: Command, _: String, _: Option<Duration>| {
        asks += 1;
        let (time, error) = answers(asks);
        at.set(time);
        Err(error)
    };
    let result = run_with(
        "job",
        &["true".to_string()],
        1,
        None,
        &mut ask,
        &|| base + at.get(),
        &|_, _| {},
        None,
    );
    (result, asks)
}

#[test]
fn an_unreachable_yardd_is_asked_again_until_it_refuses() {
    let (result, asks) = run_capped(|ask| match ask {
        1..=3 => (NEARLY, down()),
        _ => (NEARLY, CliError::Service("unauthorized".into())),
    });
    assert!(matches!(result, Err(CliError::Service(why)) if why == "unauthorized"));
    assert_eq!(asks, 4);
}

#[test]
fn a_locked_store_is_retried_at_take_and_claim() {
    let locked = || CliError::Service("sqlite: database is locked".into());
    let (result, asks) = run_capped(|ask| match ask {
        1..=2 => (NEARLY, locked()),
        _ => (NEARLY, CliError::Service("unauthorized".into())),
    });
    assert!(matches!(result, Err(CliError::Service(why)) if why == "unauthorized"));
    assert_eq!(asks, 3);
    let (result, asks) = run_capped(|ask| match ask {
        1 => (NEARLY, locked()),
        _ => (Duration::from_secs(1), locked()),
    });
    assert_eq!(result.unwrap().code, 75);
    assert_eq!(asks, 2);
    assert_eq!(
        claim(false, false, |n| if n < 3 { Err(locked()) } else { Ok(()) }),
        (Claimed::Taken, 3)
    );
    assert_eq!(
        claim(false, true, |_| Err(locked())),
        (Claimed::OutOfTime, 1)
    );
}

#[test]
fn deploying_take_past_the_cap_exits_75() {
    const CHILD: &str = "YARD_TEST_DEPLOY_TAKE_CHILD";
    // hermetic: CHILD is set by this test for the child it starts.
    if std::env::var_os(CHILD).is_none() {
        let module = module_path!().split_once("::").unwrap().1;
        let name = format!("{module}::deploying_take_past_the_cap_exits_75");
        let output = crate::testing::command(std::env::current_exe().unwrap())
            .args([name.as_str(), "--exact", "--nocapture"])
            .env(CHILD, "1")
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            output.status.success(),
            "{}\n{stderr}",
            String::from_utf8_lossy(&output.stdout)
        );
        assert!(stderr.lines().any(|line| line == "yard: no build slot within 1 s; the machine is fine, run the same command again (still waiting: deploy-26 is not finished)"), "{stderr}");
        return;
    }
    let (result, asks) = run_capped(|ask| {
        let at = if ask == 1 {
            NEARLY
        } else {
            Duration::from_secs(1)
        };
        (at, CliError::Deploying("deploy-26 is not finished".into()))
    });
    assert_eq!(result.unwrap().code, 75);
    assert_eq!(asks, 2);
}

#[test]
fn deploying_take_then_grant_runs_the_command() {
    use std::os::unix::fs::PermissionsExt;
    let dir = crate::testing::TempDir::new("slot", "deploy-take");
    let guard = dir.join("guard");
    let marker = dir.join("ran");
    std::fs::write(&guard, "#!/bin/sh\nshift 5\nexec \"$@\"\n").unwrap();
    std::fs::set_permissions(&guard, std::fs::Permissions::from_mode(0o700)).unwrap();
    let base = Instant::now();
    let at = std::cell::Cell::new(Duration::ZERO);
    let mut asks = 0;
    let mut ask = |_: Command, _: String, _: Option<Duration>| {
        asks += 1;
        at.set(NEARLY);
        if asks <= 2 {
            Err(CliError::Deploying("deploy-26 is not finished".into()))
        } else {
            Ok(Output {
                value: serde_json::json!({"key": "slot-key", "slot": 1}),
                text: String::new(),
                code: 0,
                raw: false,
                notes: Vec::new(),
            })
        }
    };
    let command = vec!["touch".to_string(), marker.to_string_lossy().into_owned()];
    let result = run_with_exe(
        "job",
        &command,
        1,
        None,
        &mut ask,
        &|| base + at.get(),
        &|_, _| {},
        None,
        &guard,
    )
    .unwrap();
    assert_eq!(result.code, 0);
    assert!(marker.exists());
    assert_eq!(asks, 3);
}

#[test]
fn deploying_claim_then_succeeds_or_ends_at_cap() {
    let deploying = || CliError::Deploying("deploy-26 is not finished".into());
    assert_eq!(
        claim(false, false, |n| if n < 3 {
            Err(deploying())
        } else {
            Ok(())
        }),
        (Claimed::Taken, 3)
    );
    let reason = std::cell::RefCell::new(String::new());
    let result = claim_waiting(
        Duration::ZERO,
        &|| false,
        &|why| {
            *reason.borrow_mut() = why.into();
            true
        },
        &|| None,
        || Err(deploying()),
    );
    assert_eq!(result, Claimed::OutOfTime);
    assert_eq!(
        no_slot_line(1, &reason.borrow()),
        "yard: no build slot within 1 s; the machine is fine, run the same command again (still waiting: deploy-26 is not finished)"
    );
}

#[test]
fn a_long_unanswered_outage_across_calls_is_a_host_fault() {
    let dir = crate::testing::TempDir::new("slot", "outage-across-calls");
    let waits = dir.join("slot-waits");
    let base = Instant::now();
    let call = || {
        let mut ask = |_: Command, _: String, _: Option<Duration>| Err(down());
        run_with_exe_state(
            "job",
            &["true".into()],
            1,
            None,
            &mut ask,
            &|| base + Duration::from_secs(1),
            &|_, _| {},
            None,
            Path::new("unused"),
            Some(&waits),
            Duration::from_secs(1800),
        )
    };
    // Each invocation has its own deadline; the first records the outage.
    // The injected clock advances from start to the first answer.
    let ticks = std::cell::Cell::new(0);
    let mut ask = |_: Command, _: String, _: Option<Duration>| Err(down());
    let first = run_with_exe_state(
        "job",
        &["true".into()],
        1,
        None,
        &mut ask,
        &|| {
            let n = ticks.get();
            ticks.set(n + 1);
            base + Duration::from_secs(u64::from(n > 0))
        },
        &|_, _| {},
        None,
        Path::new("unused"),
        Some(&waits),
        Duration::from_secs(1800),
    )
    .unwrap();
    assert_eq!(first.code, 75);
    // Simulate the passage of the documented bound without a 30-minute test.
    std::fs::write(
        dir.join("slot-yardd-outage"),
        wall_ms().saturating_sub(1_800_000).to_string(),
    )
    .unwrap();
    let error = call().unwrap_err();
    assert_eq!(error.code(), 3);
    assert!(
        error
            .to_string()
            .contains("yardd is unreachable for 1800 s; host fault")
    );
}

#[test]
fn a_recovered_full_host_answers_even_when_the_outage_bound_is_near_or_past() {
    for age in [1_790_000, 1_801_000] {
        let dir = crate::testing::TempDir::new("slot", "outage-full-host");
        let waits = dir.join("slot-waits");
        let outage_file = dir.join("slot-yardd-outage");
        std::fs::write(&outage_file, wall_ms().saturating_sub(age).to_string()).unwrap();
        let base = Instant::now();
        let elapsed = std::cell::Cell::new(Duration::ZERO);
        let mut ask = |command: Command, _: String, within: Option<Duration>| {
            if matches!(
                command,
                Command::Build(BuildCommand::Slot {
                    command: SlotCommand::Waited { .. }
                })
            ) {
                return Ok(Output {
                    value: serde_json::json!({}),
                    text: String::new(),
                    code: 0,
                    raw: false,
                    notes: Vec::new(),
                });
            }
            // A healthy full host answers its take after its 30-second long poll.
            elapsed.set(Duration::from_secs(540));
            if within.is_some_and(|within| within <= Duration::from_secs(30)) {
                return Err(CliError::TimedOut("take timed out".into()));
            }
            Ok(Output {
                value: serde_json::json!({"held":"full", "why":"slots are full"}),
                text: String::new(),
                code: 0,
                raw: false,
                notes: Vec::new(),
            })
        };
        let result = run_with_exe_state(
            "job",
            &["true".into()],
            540,
            None,
            &mut ask,
            &|| base + elapsed.get(),
            &|_, _| {},
            None,
            Path::new("unused"),
            Some(&waits),
            Duration::from_secs(1800),
        )
        .unwrap();
        assert_eq!(result.code, 75);
        assert_eq!(result.value["held"], "full");
        assert!(!outage_file.exists());
    }
}

#[test]
fn a_short_outage_then_grant_runs_the_command() {
    use std::os::unix::fs::PermissionsExt;
    let dir = crate::testing::TempDir::new("slot", "outage-grant");
    let waits = dir.join("slot-waits");
    let guard = dir.join("guard");
    let marker = dir.join("ran");
    std::fs::write(&guard, "#!/bin/sh\nshift 5\nexec \"$@\"\n").unwrap();
    std::fs::set_permissions(&guard, std::fs::Permissions::from_mode(0o700)).unwrap();
    let base = Instant::now();
    let mut asks = 0;
    let mut ask = |_: Command, _: String, _: Option<Duration>| {
        asks += 1;
        if asks == 1 {
            Err(down())
        } else {
            Ok(Output {
                value: serde_json::json!({"key":"slot-key", "slot":1}),
                text: String::new(),
                code: 0,
                raw: false,
                notes: Vec::new(),
            })
        }
    };
    let result = run_with_exe_state(
        "job",
        &["touch".into(), marker.to_string_lossy().into_owned()],
        1,
        None,
        &mut ask,
        &|| base + NEARLY,
        &|_, _| {},
        None,
        &guard,
        Some(&waits),
        Duration::from_secs(1800),
    )
    .unwrap();
    assert_eq!(result.code, 0);
    assert!(marker.exists());
    assert!(!dir.join("slot-yardd-outage").exists());
}

#[test]
fn an_unreachable_yardd_at_the_cap_exits_75() {
    let (result, asks) = run_capped(|ask| match ask {
        1 => (NEARLY, down()),
        _ => (Duration::from_secs(1), down()),
    });
    let output = result.unwrap();
    assert_eq!(output.code, 75);
    assert_eq!(output.value["held"], "yardd");
    assert_eq!(asks, 2);
}

/// The ask made at the cap may find yardd back: what it refuses is still its
/// error, not a wait that ran out.
#[test]
fn an_error_yardd_answers_at_the_cap_still_ends_the_run_as_that_error() {
    let (result, asks) = run_capped(|_| {
        (
            Duration::from_secs(1),
            CliError::Service("unauthorized".into()),
        )
    });
    assert!(matches!(result, Err(CliError::Service(_))));
    assert_eq!(asks, 1);
}

/// The guard's claim of `answers`, ask by ask, with the caller there or gone
/// and the cap passed or not.
fn claim(gone: bool, late: bool, answers: impl Fn(u32) -> Result<(), CliError>) -> (Claimed, u32) {
    let asks = std::cell::Cell::new(0);
    let claimed = claim_waiting(
        Duration::from_millis(1),
        &|| gone,
        &|_| late,
        &|| None,
        || {
            asks.set(asks.get() + 1);
            answers(asks.get())
        },
    );
    (claimed, asks.get())
}

#[test]
fn a_claim_yardd_does_not_answer_is_asked_again_past_three_tries() {
    let answers = |ask| match ask {
        1..=5 => Err(down()),
        _ => Ok(()),
    };
    assert_eq!(claim(false, false, answers), (Claimed::Taken, 6));
}

#[test]
fn a_claim_yardd_does_not_answer_ends_at_the_cap_or_with_the_caller() {
    let never = |_| Err(down());
    assert_eq!(claim(false, true, never), (Claimed::OutOfTime, 1));
    assert_eq!(claim(true, false, never), (Claimed::Refused, 1));
}

/// An error yardd answers ends the claim at that ask, also when the asks
/// before it had no answer.
#[test]
fn a_claim_yardd_refuses_ends_at_once() {
    let refused = || Err(CliError::Service("unauthorized".into()));
    assert_eq!(claim(false, false, |_| refused()), (Claimed::Refused, 1));
    let back = |ask| match ask {
        1..=2 => Err(down()),
        _ => refused(),
    };
    assert_eq!(claim(false, false, back), (Claimed::Refused, 3));
}
