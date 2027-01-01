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
    stdin: &mut dyn Read,
    guard: Guard<'_>,
) -> Result<Output, CliError> {
    let Command::Unpark(UnparkArgs {
        ticket,
        by,
        model: Some(asked),
        why,
        ruling,
        ruling_file,
        ..
    }) = command
    else {
        return Err(not_this_command(command));
    };
    let by = named(by)?;
    check_unpark_flags(command)?;
    let ruling = ruling_text(ruling.as_deref(), ruling_file.as_deref(), stdin)?;
    // A role's move names its reason: `--ruling` or `--ruling-file`, or, for
    // a bare move, `--why`.
    ruling_given(config, by, "unpark", why.is_some() || ruling.is_some())?;
    let choose = |report: &ParkReport| {
        let parked = parked_job(store, config, *ticket, report)?;
        let entry = chosen(config, report, parked.list, asked)?;
        rules(store, *ticket, parked, entry, config)?;
        Ok((parked.list, entry.recorded()))
    };
    let Some(ruling) = ruling else {
        let row = store.unpark_to_model(*ticket, by, why.as_deref(), choose, guard)?;
        let text = event_line(&row);
        return Output::new(row, text);
    };
    let ruled = crate::store::Ruled {
        kind: crate::store::DecisionKind::Role,
        ruling: &ruling,
        doc: None,
        body: None,
        not_a_gap: false,
        proof: None,
    };
    let decision = store.unpark_to_model_ruled(*ticket, by, ruled, choose, guard)?;
    let text = format!(
        "{} recorded; {ticket} may run again on {asked}",
        decision.name()
    );
    Output::new(decision, text)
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
/// (under `review_family = "different"`), a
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
    let barred = config.models.review_family == crate::config::ReviewFamily::Different;
    let authors = store.author_families(ticket).map_err(|e| e.to_string())?;
    let quota = store.quota_view(&config.quota).map_err(|e| e.to_string())?;
    if reviews && barred && authors.contains(&entry.family) {
        // The entries of the step's list that would run: another family's,
        // under no quota bar.
        let mut working: Vec<String> = Vec::new();
        if let Some(step) = config.models.of(parked.list) {
            for other in Tier::ALL.iter().flat_map(|tier| step.get(*tier)) {
                let usable = !authors.contains(&other.family)
                    && quota
                        .bar(&other.provider(), other.quota_key.as_deref())
                        .is_none();
                if usable && !working.contains(&other.recorded()) {
                    working.push(other.recorded());
                }
            }
        }
        let would_work = match working.is_empty() {
            true => format!(
                "the {} list holds no entry of another family that can run",
                parked.list
            ),
            false => format!("the entries that would work: {}", working.join(", ")),
        };
        return Err(format!(
            "the family rule: {} is of family {}, which wrote the change; {would_work}",
            entry.recorded(),
            entry.family
        ));
    }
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
