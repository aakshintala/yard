//! `yard unpark <ticket> --model <model>[:<effort>]`: a role moves a parked
//! ticket to another entry of the parked step's list (`docs/design/
//! models.md`, section 3).

use super::*;
use crate::conductor::{ParkReport, Step};
use crate::types::Tier;

/// The parks `--model` answers.
const MOVABLE: [ParkReason; 4] = [
    ParkReason::JobFailed,
    ParkReason::FindingStuck,
    ParkReason::RoundLimit,
    ParkReason::NoProgress,
];

pub(in crate::cli) fn unpark_to_model(
    command: &Command,
    store: &Store,
    config: &Config,
    guard: Guard<'_>,
) -> Result<Output, CliError> {
    let Command::Unpark(UnparkArgs {
        ticket,
        by,
        model: Some(asked),
        ..
    }) = command
    else {
        return Err(not_this_command(command));
    };
    let by = named(by)?;
    check_unpark_flags(command)?;
    let choose = |report: &ParkReport| {
        let (step, entry) = chosen(config, report, asked)?;
        rules(store, *ticket, step, entry)?;
        Ok((step, entry.recorded()))
    };
    let row = store.unpark_to_model(*ticket, by, choose, guard)?;
    let text = event_line(&row);
    Output::new(row, text)
}

/// The list of the parked step and the entry on it `asked` names: the one
/// entry of model `asked` when the lists hold that model at one effort
/// only, else the entry recorded as `asked`.
fn chosen<'a>(
    config: &'a Config,
    report: &ParkReport,
    asked: &str,
) -> Result<(JobKind, &'a crate::config::Model), String> {
    let reason = report.reason;
    if !MOVABLE.contains(&reason) {
        return Err(format!(
            "--model answers a job_failed, finding_stuck, round_limit or no_progress park; this \
             one is {}",
            serde_json::to_value(reason).unwrap_or_default()
        ));
    }
    let step = list_of(report.step).ok_or_else(|| {
        format!(
            "the ticket parked at the {} step, which runs no model",
            report.step
        )
    })?;
    let lists = config
        .models
        .of(step)
        .ok_or_else(|| format!("no {step} list is configured"))?;
    let mut entries: Vec<&crate::config::Model> = Vec::new();
    for entry in Tier::ALL.iter().flat_map(|tier| lists.get(*tier)) {
        if !entries
            .iter()
            .any(|seen| seen.recorded() == entry.recorded())
        {
            entries.push(entry);
        }
    }
    // A bare model name takes its one entry; `<model>:<effort>` takes the
    // entry recorded so.
    let mut named: Vec<&&crate::config::Model> = entries
        .iter()
        .filter(|entry| entry.model == asked)
        .collect();
    if named.is_empty() {
        named = entries
            .iter()
            .filter(|entry| entry.recorded() == asked)
            .collect();
    }
    match named.as_slice() {
        [entry] => Ok((step, entry)),
        [] => Err(format!(
            "the list rule: {asked} is on no tier's {step} list, which holds {}",
            entries
                .iter()
                .map(|entry| entry.recorded())
                .collect::<Vec<_>>()
                .join(", ")
        )),
        many => Err(format!(
            "{asked} is ambiguous: the {step} list holds it at {}; name one as {asked}:<effort>",
            many.iter()
                .map(|entry| entry.recorded())
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

/// The model list a job at `step` walks; `None` for a step that runs no
/// model.
fn list_of(step: Step) -> Option<JobKind> {
    Some(match step {
        Step::Diagnose => JobKind::Diagnose,
        Step::Questions => JobKind::Questions,
        Step::Build => JobKind::Build,
        Step::Review => JobKind::Review,
        Step::Fix => JobKind::Fix,
        Step::Verify => JobKind::Verify,
        _ => return None,
    })
}

/// Refuse `entry` when section 3's family or quota rules bar it: a review,
/// behaviour or verify job never runs on a family that wrote the change,
/// and no job runs on a provider that is out.
fn rules(
    store: &Store,
    ticket: TicketId,
    step: JobKind,
    entry: &crate::config::Model,
) -> Result<(), String> {
    let reviews = matches!(step, JobKind::Review | JobKind::Behaviour | JobKind::Verify);
    let authors = store.author_families(ticket).map_err(|e| e.to_string())?;
    if reviews && authors.contains(&entry.family) {
        return Err(format!(
            "the family rule: {} is of family {}, which wrote the change",
            entry.recorded(),
            entry.family
        ));
    }
    let quota = store.quota_view().map_err(|e| e.to_string())?;
    if let Some(why) = quota.out.get(&entry.provider()) {
        return Err(format!("the quota rule: {why}"));
    }
    Ok(())
}
