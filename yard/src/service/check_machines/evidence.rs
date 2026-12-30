//! Evidence retained from check machines and reused by ordinary local checks.
//! Edit for remote answers, fallback inputs and their logs.

use super::*;

/// Evidence from an ended remote failure: key, head, log and optional JUnit
/// report. Written before settlement so a restart cannot lose the rerun inputs.
pub(super) const REMOTE_FAILURE: &str = "check_machine.failure";

pub(super) fn remember(
    remote: &Remote<'_>,
    store: &Store,
    run: &CheckMachineRun,
    machine: &str,
    status: &CommandStatus,
) -> Result<(), PortError> {
    let log = remote
        .rental
        .read_file(machine, "/opt/yard-check/check.log")
        .unwrap_or_else(|_| status.stdout.clone());
    let report = remote.test_report.and_then(|path| {
        remote
            .rental
            .read_file(machine, &format!("/home/lane/checkout/{path}"))
            .ok()
    });
    store
        .append_event(
            run.ticket,
            REMOTE_FAILURE,
            &serde_json::json!({
                "key": run.reservation.key,
                "head": run.reservation.head,
                "log": log,
                "report": report,
            }),
        )
        .map_err(stored)?;
    Ok(())
}

/// First local wait, kept while the check runs elsewhere, not an active wait.
const REMOTE_WAIT: &str = "check_machine.wait";

pub(crate) fn remember_wait(
    store: &Store,
    slots: &crate::service::gate::BuildSlots,
    key: &str,
    spec: &JobSpec,
) -> Result<(), PortError> {
    if store
        .last_event_named(spec.ticket, REMOTE_WAIT)
        .map_err(stored)?
        .is_some_and(|event| event["key"].as_str() == Some(key))
    {
        return Ok(());
    }
    let age = slots.ticket_wait_age(spec.ticket).unwrap_or_default();
    let began = store
        .now()
        .0
        .saturating_sub(i64::try_from(age.as_millis()).unwrap_or(i64::MAX));
    store
        .append_event(
            spec.ticket,
            REMOTE_WAIT,
            &serde_json::json!({
                "key": key, "head": spec.head, "began_ms": began,
            }),
        )
        .map_err(stored)?;
    Ok(())
}

pub(crate) fn restore_wait(
    store: &Store,
    slots: &crate::service::gate::BuildSlots,
    spec: &JobSpec,
) -> Result<(), PortError> {
    if spec.kind != JobKind::Check
        || spec.command.is_some()
        || slots.ticket_wait_age(spec.ticket).is_some()
    {
        return Ok(());
    }
    let Some(event) = store
        .last_event_named(spec.ticket, REMOTE_WAIT)
        .map_err(stored)?
    else {
        return Ok(());
    };
    if spec.head.as_ref().map(|head| head.0.as_str()) != event["head"].as_str() {
        return Ok(());
    }
    let key = event["key"].as_str().unwrap_or_default();
    let fallback = store
        .check_machine_run(key)
        .map_err(stored)?
        .and_then(|run| run.usage)
        .is_some_and(|usage| usage.result != CheckMachineResult::Pass);
    if fallback && let Some(began) = event["began_ms"].as_i64() {
        let age = u64::try_from(store.now().0.saturating_sub(began)).unwrap_or(0);
        slots.carry_ticket_place(spec.ticket, Duration::from_millis(age));
    }
    Ok(())
}

/// The named remote failure for this exact local check, if any. Never infer
/// names from a log when the configured report was absent or unreadable.
pub(crate) fn rerun(
    store: &Store,
    spec: &JobSpec,
) -> Result<Option<crate::ports::job_runner::CheckRerun>, PortError> {
    if spec.kind != JobKind::Check || spec.command.is_some() {
        return Ok(None);
    }
    let Some(evidence) = store
        .last_event_named(spec.ticket, REMOTE_FAILURE)
        .map_err(stored)?
    else {
        return Ok(None);
    };
    let head = spec.head.as_ref().map(|head| head.0.as_str());
    if evidence["head"].as_str() != head || head.is_none() {
        return Ok(None);
    }
    let Some(report) = evidence["report"].as_str() else {
        return Ok(None);
    };
    let named = crate::ports::job_runner::test_report::parse(report)
        .is_ok_and(|(failed, _)| !failed.is_empty());
    if !named {
        return Ok(None);
    }
    let key = evidence["key"].as_str().unwrap_or_default();
    let settled = store
        .check_machine_run(key)
        .map_err(stored)?
        .and_then(|run| run.usage)
        .is_some_and(|usage| usage.result == CheckMachineResult::Failed);
    Ok(settled.then(|| crate::ports::job_runner::CheckRerun {
        log: evidence["log"].as_str().unwrap_or_default().to_string(),
        report: report.to_string(),
    }))
}

/// Settle a run no rental is configured for any more, so its check falls back
/// to its host.
pub(crate) fn abandon(store: &Store, key: &str) -> Result<JobState, PortError> {
    let run = load(store, key)?;
    match run.usage {
        Some(usage) if usage.result == CheckMachineResult::Pass => Ok(JobState::Succeeded),
        Some(_) => Ok(JobState::Failed),
        None => {
            let most = run.reservation.max_seconds;
            settle(store, &run, most, CheckMachineResult::NoResult)?;
            Ok(JobState::Failed)
        }
    }
}

/// What the ended command says of `head`. Only the driver's own last line and
/// exit code count, as `deploy/run-check.sh` states them.
pub(super) fn outcome(status: &CommandStatus, head: &str) -> End {
    let last = status.stdout.lines().next_back().unwrap_or_default();
    let passed = format!("# yard-check passed {head}");
    if status.exit_code == Some(0) && last == passed {
        return End {
            result: CheckMachineResult::Pass,
            why: "the check passed".into(),
            clean: true,
        };
    }
    if let Some(code) = last.strip_prefix("# yard-check failed ") {
        return End {
            result: CheckMachineResult::Failed,
            why: format!("the check exited {code}; it runs again on its host"),
            clean: true,
        };
    }
    let said = status.stderr.lines().next_back().unwrap_or("no answer");
    End::no_result(format!("exit {:?}: {said}", status.exit_code), true)
}

/// What a settled run gives the conductor. A pass is a check's own pass; the
/// log names the machine and the cost.
pub(crate) fn result(store: &Store, handle: &JobHandle) -> Result<JobResult, PortError> {
    let key = key_of(&handle.0).unwrap_or(&handle.0);
    let run = load(store, key)?;
    let usage = run
        .usage
        .ok_or_else(|| failed(format!("{key} has not ended")))?;
    let (did, exit) = match usage.result {
        CheckMachineResult::Pass => ("passed", "0"),
        CheckMachineResult::Failed => ("failed", "1"),
        CheckMachineResult::NoResult => ("gave no result", "75"),
        CheckMachineResult::Stopped => ("was stopped", "143"),
    };
    Ok(JobResult {
        log: format!(
            "the check {did} on check machine {} ({} s, ${:.2})",
            usage.machine, usage.seconds, usage.dollars
        ),
        tokens: None,
        usage: Default::default(),
        output: JobOutput::Check {
            failed: vec![],
            failed_on_base: vec![],
            exit: exit.to_string(),
            flaky: vec![],
            running: vec![],
            base_timed_out: false,
            token_lost: false,
            test_report: None,
        },
        errors: None,
        cut: false,
    })
}

/// Whether the run behind `handle` ended with anything but a pass: the job is
/// lost, not failed, and its check resumes locally with named reruns or a whole check.
pub(crate) fn lost(store: &Store, handle: &JobHandle) -> bool {
    key_of(&handle.0).is_some_and(|key| {
        let run = store.check_machine_run(key).ok().flatten();
        run.and_then(|run| run.usage)
            .is_some_and(|usage| usage.result != CheckMachineResult::Pass)
    })
}
