//! The activation check of a role placed on another machine: asked of that
//! account's runner, and recorded for that host, account and policy (t-3255).

use super::tool_check::Tool;
use super::*;
use crate::config::RoleMachine;
use crate::ports::job_runner::TargetTool;
use crate::worker::protocol::{TargetCheck, ToolReport};

fn target(host: &str) -> TargetTool {
    TargetTool {
        host: host.to_string(),
        account: "yard-role".to_string(),
        policy_digest: "a".repeat(64),
        report: ToolReport {
            found: true,
            signed_in: Some(true),
            login_unread: false,
            version: Some("1.0".to_string()),
            home: None,
            sign_in_made: None,
        },
    }
}

fn place_on(tool: &Tool, host: &str) {
    tool.h.jobs.place_on(target(host));
}

/// Yard's configuration gives the role an account on `host`.
fn share_a_machine(tool: &mut Tool, host: &str) {
    let machine = tool.h.config.hosts.values().next().unwrap().clone();
    tool.h.config.hosts.insert(host.to_string(), machine);
    let account = RoleMachine {
        account: "yard-role".to_string(),
        uid: 900,
        runner: "/run/yard-role/runner.sock".into(),
        policy_digest: "a".repeat(64),
    };
    let roles = tool.h.config.roles.as_mut().unwrap();
    let role = roles.get_mut(ROLE).unwrap();
    role.machines.insert(host.to_string(), account);
}

/// The role placed on `second`, with claude 1.0 there and one run queued.
pub(super) fn placed() -> (Tool, i64) {
    let tool = Tool::new();
    place_on(&tool, "second");
    let id = tool.queue();
    (tool, id)
}

pub(super) fn report(version: &str, result: &str) -> String {
    json!({"driver": "claude", "version": version, "result": result, "steps": [
        {"step": 6, "name": "refusal", "required": true, "result": result, "detail": "the call ran"},
    ]})
    .to_string()
}

pub(super) fn ended(report: Option<String>) -> Result<TargetCheck, &'static str> {
    Ok(TargetCheck::Ended {
        failure: None,
        report,
    })
}

/// A tick that starts nothing, and why it held `id`.
fn holds(tool: &Tool, id: i64) -> String {
    assert_eq!(tool.h.tick(), Vec::<i64>::new());
    tool.held(id).unwrap()
}

#[test]
fn a_placed_role_starts_once_its_own_machine_passed_the_check() {
    let (tool, id) = placed();

    let being = "claude 1.0 is being checked for account yard-role on second";
    assert_eq!(holds(&tool, id), being);
    assert_eq!(holds(&tool, id), being);
    // Both asks name one attempt, which the runner starts once.
    let asked = tool.h.jobs.target_checks();
    assert_eq!(asked.len(), 2);
    assert_eq!(asked[0], asked[1]);
    assert_eq!((&*asked[0].0, &*asked[0].1), ("claude", "1.0"));

    tool.h
        .jobs
        .target_checks_say(ended(Some(report("1.0", "passed"))));
    Tool::starts(tool.h.tick(), &[id]);

    // The pass is kept: another run asks for no check, and none ran here.
    let asked = tool.h.jobs.target_checks().len();
    let next = tool.queue();
    Tool::starts(tool.h.tick(), &[next]);
    assert_eq!(tool.h.jobs.target_checks().len(), asked);
    assert_eq!(tool.runs(), 0);
}

#[test]
fn a_lost_link_during_a_check_records_nothing_and_asks_for_the_same_attempt() {
    let (tool, id) = placed();
    holds(&tool, id);

    tool.h.jobs.target_checks_say(Err("the link is down"));
    assert_eq!(
        holds(&tool, id),
        "claude 1.0 cannot be checked for account yard-role on second: job runner: the link is down"
    );

    // However long the link was away, the attempt's name has not changed.
    tool.h.clock.advance(Duration::from_secs(7 * 60 * 60));
    tool.h.jobs.target_checks_say(Ok(TargetCheck::Running));
    holds(&tool, id);
    let asked = tool.h.jobs.target_checks();
    assert_eq!(asked.len(), 3);
    assert!(asked.iter().all(|ask| ask == &asked[0]), "{asked:?}");
}

#[test]
fn a_failed_check_holds_the_placed_role_and_alerts_name_its_machine() {
    let (tool, id) = placed();
    tool.h
        .jobs
        .target_checks_say(ended(Some(report("1.0", "failed"))));
    let why = "claude 1.0 failed its activation check for account yard-role on second: step 6 refusal: the call ran";
    assert_eq!(holds(&tool, id), why);
    let alerts = tool.alerts("chief");
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert!(
        alerts[0]
            .contains("claude 1.0 failed its activation check for account yard-role on second."),
        "{}",
        alerts[0]
    );

    // Another machine fails too, then passes: only its own alert ends.
    place_on(&tool, "third");
    holds(&tool, id);
    let second = "tool-check:claude:1.0:second/yard-role";
    let third = "tool-check:claude:1.0:third/yard-role";
    assert!(tool.open(second) && tool.open(third));
    tool.h.clock.advance(Duration::from_secs(6 * 60 * 60));
    tool.h
        .jobs
        .target_checks_say(ended(Some(report("1.0", "passed"))));
    Tool::starts(tool.h.tick(), &[id]);
    assert!(tool.open(second));
    assert!(!tool.open(third));
}

#[test]
fn a_failed_check_is_retried_as_a_new_attempt_after_six_hours() {
    let (tool, id) = placed();
    tool.h
        .jobs
        .target_checks_say(ended(Some(report("1.0", "failed"))));
    let why = holds(&tool, id);

    tool.h.clock.advance(Duration::from_secs(6 * 60 * 60 - 1));
    assert_eq!(holds(&tool, id), why);
    assert_eq!(tool.h.jobs.target_checks().len(), 1);

    tool.h.clock.advance(Duration::from_secs(1));
    tool.h.jobs.target_checks_say(Ok(TargetCheck::Running));
    assert_eq!(holds(&tool, id), why);
    let asked = tool.h.jobs.target_checks();
    assert_eq!(asked.len(), 2);
    assert_ne!(asked[0].2, asked[1].2);
}

#[test]
fn a_check_that_gives_no_result_holds_and_is_retried_after_half_an_hour() {
    let timed_out = Ok(TargetCheck::Ended {
        failure: Some("the check timed out".to_string()),
        report: None,
    });
    for (said, why) in [
        (timed_out, "the check timed out"),
        (ended(None), "the check gave no report"),
        (
            ended(Some(report("2.0", "passed"))),
            "the check reported claude 2.0, not this version",
        ),
    ] {
        let (tool, id) = placed();
        tool.h.jobs.target_checks_say(said);
        let why = format!("claude 1.0 is not checked for account yard-role on second: {why}");
        assert_eq!(holds(&tool, id), why);

        tool.h.clock.advance(Duration::from_secs(30 * 60 - 1));
        assert_eq!(holds(&tool, id), why);
        assert_eq!(tool.h.jobs.target_checks().len(), 1);

        tool.h.clock.advance(Duration::from_secs(1));
        tool.h.jobs.target_checks_say(Ok(TargetCheck::Running));
        holds(&tool, id);
        let asked = tool.h.jobs.target_checks();
        assert_eq!(asked.len(), 2);
        assert_ne!(asked[0].2, asked[1].2);
    }
}

#[test]
fn a_machine_with_no_check_configured_holds_whatever_yardds_own_config_says() {
    let (mut tool, id) = placed();
    // Unset here lets a local role through at first; never a placed one.
    tool.h.config.jobs.activation_check = None;
    tool.h.jobs.target_checks_say(Ok(TargetCheck::Unset));

    assert_eq!(
        holds(&tool, id),
        "claude 1.0 has no activation check for account yard-role on second: the administrator there must set activation_check under [role.target] in the role's runner config and restart the runner"
    );
    assert!(tool.open("tool-check-unset:claude:1.0:second/yard-role"));

    // Once it is set there, the next tick needs no wait.
    tool.h
        .jobs
        .target_checks_say(ended(Some(report("1.0", "passed"))));
    Tool::starts(tool.h.tick(), &[id]);
    assert!(!tool.open("tool-check-unset:claude:1.0:second/yard-role"));
}

#[test]
fn the_chief_is_told_once_for_each_sign_in_when_thirty_days_of_its_year_are_left() {
    const DAY: u64 = 24 * 60 * 60;
    let (mut tool, id) = placed();
    share_a_machine(&mut tool, "second");
    let reports = |made: &str| {
        let mut target = target("second");
        target.report.sign_in_made = Some(made.to_string());
        tool.h.jobs.place_on(target);
        holds(&tool, id);
    };
    let told = || {
        let alerts = tool.alerts("chief");
        let about = |text: &&String| text.contains("Claude sign-in on second");
        alerts.iter().filter(about).cloned().collect::<Vec<_>>()
    };

    // The test's clock starts in 1970. A day to come is not believed.
    reports("1970-01-01");
    reports("1971-01-01");
    tool.h.clock.advance(Duration::from_secs(334 * DAY));
    tool.h.tick();
    assert_eq!(told(), Vec::<String>::new());

    tool.h.clock.advance(Duration::from_secs(DAY));
    tool.h.tick();
    tool.h.tick();
    let [alert] = told().try_into().unwrap();
    assert!(alert.contains("ends on 1971-01-01"), "{alert}");
    assert!(tool.open("machine-sign-in:second:1970-01-01"));

    // A new one ends the alert; an account still on the old one changes nothing.
    reports("1970-12-02");
    reports("1970-01-01");
    assert!(!tool.open("machine-sign-in:second:1970-01-01"));
    let kept = tool.h.store.machine_sign_in("second").unwrap().unwrap();
    assert_eq!((&*kept.made, kept.days), ("1970-12-02", 0));
    assert_eq!(told().len(), 1);
}
