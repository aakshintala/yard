//! `yard unpark <ticket> --model <model>[:<effort>]`: a role moves a parked
//! ticket to another entry of the parked step's list (`docs/design/
//! models.md`, section 3).

use super::*;
use crate::conductor::ParkReport;
use crate::conductor::{ParkedJob, parked_job};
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
        why,
        ..
    }) = command
    else {
        return Err(not_this_command(command));
    };
    let by = named(by)?;
    check_unpark_flags(command)?;
    // A role's move names its reason as a bare unpark does: `--why`.
    ruling_given(config, by, "unpark", why.is_some())?;
    let choose = |report: &ParkReport| {
        let parked = parked_job(store, config, *ticket, report)?;
        let entry = chosen(config, report, parked.list, asked)?;
        rules(store, *ticket, parked, entry, config)?;
        Ok((parked.list, entry.recorded()))
    };
    let row = store.unpark_to_model(*ticket, by, why.as_deref(), choose, guard)?;
    let text = event_line(&row);
    Output::new(row, text)
}

/// The entry of `step`'s list `asked` names: the one entry of model
/// `asked` when the list holds that model at one effort only, else the
/// entry recorded as `asked`.
fn chosen<'a>(
    config: &'a Config,
    report: &ParkReport,
    step: JobKind,
    asked: &str,
) -> Result<&'a crate::config::Model, String> {
    let reason = report.reason;
    if !MOVABLE.contains(&reason) {
        return Err(format!(
            "--model answers a job_failed, finding_stuck, round_limit or no_progress park; this \
             one is {}",
            serde_json::to_value(reason).unwrap_or_default()
        ));
    }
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
        [entry] => Ok(entry),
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

/// Refuse `entry` when section 3's family or quota rules bar it: a review,
/// behaviour or verify job never runs on a family that wrote the change
/// (where the repo's review asks for `"different"`), a
/// fix job runs on the build's family while the list has a usable entry of
/// it, and no job runs on a provider that is out.
fn rules(
    store: &Store,
    ticket: TicketId,
    parked: ParkedJob,
    entry: &crate::config::Model,
    config: &Config,
) -> Result<(), String> {
    let reviews = matches!(
        parked.job,
        JobKind::Review | JobKind::Behaviour | JobKind::Verify
    );
    // Under `prefer_different` the family is a preference and a pin is a
    // role's explicit choice.
    let repo = store.ticket(ticket).map_err(|e| e.to_string())?.repo;
    let barred = config.review_rule(&repo).family == crate::config::ReviewFamily::Different;
    let authors = store.author_families(ticket).map_err(|e| e.to_string())?;
    if reviews && barred && authors.contains(&entry.family) {
        return Err(format!(
            "the family rule: {} is of family {}, which wrote the change",
            entry.recorded(),
            entry.family
        ));
    }
    let quota = store.quota_view(&config.quota).map_err(|e| e.to_string())?;
    if let Some(why) = quota.bar(&entry.provider(), entry.quota_key.as_deref()) {
        return Err(format!("the quota rule: {why}"));
    }
    if parked.job == JobKind::Fix
        && let Some(builder) = store.build_family(ticket).map_err(|e| e.to_string())?
        && entry.family != builder
        && let Some(lists) = config.models.of(parked.list)
        && let Some(usable) = Tier::ALL
            .iter()
            .flat_map(|tier| lists.get(*tier))
            .find(|other| {
                other.family == builder
                    && quota
                        .bar(&other.provider(), other.quota_key.as_deref())
                        .is_none()
            })
    {
        return Err(format!(
            "the family rule: {} is of family {}, but the build is of family {builder} and the \
             {} list has a usable entry of it, {}; another fix family is the last resort",
            entry.recorded(),
            entry.family,
            parked.list,
            usable.recorded()
        ));
    }
    Ok(())
}
