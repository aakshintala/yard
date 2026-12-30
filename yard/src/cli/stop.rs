//! `yard stop` and `yard settings`: a stop's report and headline, the record of
//! a lane's stop, stopping a ticket's running jobs, and the operator settings
//! command.
//!
//! Edit it for: A change to what a stop does or reports, or to `yard settings`.

use super::*;

/// The headline of the report a stop sends (console-api.md,
/// Headlines): "<ticket> was stopped by <by>: <reason>", the reason being
/// the first non-empty line of `why`, trimmed. One over 140 bytes has the
/// reason cut at a character boundary and ended with "…", so the whole is at
/// most 140 bytes; the template's words and the id are never cut.
pub fn stop_headline(ticket: TicketId, by: &str, why: &str) -> String {
    let reason = why
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default();
    let head = format!("{ticket} was stopped by {by}: ");
    let whole = format!("{head}{reason}");
    if whole.len() <= crate::store::HEADLINE_MAX {
        return whole;
    }
    let room = crate::store::HEADLINE_MAX.saturating_sub(head.len() + "…".len());
    let mut end = room.min(reason.len());
    while !reason.is_char_boundary(end) {
        end -= 1;
    }
    format!("{head}{}…", reason[..end].trim_end())
}

/// Tell the role that takes `ticket`'s `stopped` park (flywheel unless a
/// role's `parks` list holds `stopped`; an open `stopped` park keeps its
/// own taker) that `by` stopped `jobs` of it and
/// why; nothing when no job was stopped or that role is the stopper.
/// The post's first line is [`stop_headline`]; the rest of its body holds
/// the whole of `why`.
pub(crate) fn report_stop(
    store: &Store,
    ticket: TicketId,
    by: &str,
    why: &str,
    jobs: &[JobId],
) -> Result<(), StoreError> {
    if jobs.is_empty() {
        return Ok(());
    }
    let taker = store.stopped_taker(ticket)?;
    if by == taker {
        return Ok(());
    }
    let jobs: Vec<String> = jobs.iter().map(ToString::to_string).collect();
    store.new_post_headed(
        &NewPost {
            sender: by.to_string(),
            addressee: Some(taker),
            kind: PostKind::Post,
            ticket: Some(ticket),
            reply_to: None,
            body: format!(
                "{by} stopped {ticket}'s job {}: {why}. It parks `stopped` for you.{}",
                jobs.join(", "),
                match store.pending_until(ticket)? {
                    Some(trigger) => format!(
                        " It unparks when {}, unless you act first.",
                        crate::store::shown_trigger(&trigger)
                    ),
                    None => String::new(),
                }
            ),
        },
        &[],
        &stop_headline(ticket, by, why),
    )?;
    Ok(())
}

/// [`report_stop`], once the stop is recorded: a failure to post is a
/// warning to print beside the stop's success, never an error, since a retry
/// would record the stop again.
pub(super) fn report_recorded_stop(
    store: &Store,
    ticket: TicketId,
    by: &str,
    why: &str,
    jobs: &[JobId],
) -> Option<String> {
    report_stop(store, ticket, by, why, jobs)
        .err()
        .map(|error| {
            format!(
                "warning: the stop is recorded, but its report to the role that takes the park was not posted: {error}"
            )
        })
}

/// The reason a stop gives, trimmed; blank is a usage error.
pub(crate) fn stop_why(why: &str) -> Result<&str, CliError> {
    match why.trim() {
        "" => Err(CliError::Usage(
            "give --why: why the job is stopped".to_string(),
        )),
        why => Ok(why),
    }
}

/// Record `job.stopped` for every job of `ticket` that has not ended, with
/// `why` and what the worktree held (read before anything stops), and report
/// it to the role that takes the `stopped` park. For a stop that parks the ticket itself (`yard lane stop`
/// and the console's Stop): the jobs are stopped by the caller afterwards.
/// Returns the jobs recorded, and a warning when the report could not be posted: the stop stands, so it is no error.
pub(crate) fn record_lane_stop(
    store: &Store,
    ticket: TicketId,
    by: &str,
    why: &str,
    state: Option<&WorktreeState>,
) -> Result<(Vec<JobId>, Option<String>), StoreError> {
    let mut recorded = Vec::new();
    for job in store.unfinished_jobs(ticket)? {
        let began = store.now();
        let wrote = store.append_unless_ended_before(ticket, job.id, began, || {
            let event = Event::JobStopped {
                job: job.id,
                by: by.to_string(),
                why: Some(why.to_string()),
                head: state.map(|state| state.head.clone()),
                uncommitted: state
                    .map(|state| state.uncommitted.clone())
                    .unwrap_or_default(),
            };
            Ok(event.to_row()?)
        })?;
        if wrote {
            recorded.push(job.id);
        }
    }
    let warning = report_recorded_stop(store, ticket, by, why, &recorded);
    Ok((recorded, warning))
}

/// A stop's `--until`: the trigger as written, if one is given, and the
/// configured hosts, the only ones `host:<name>:free` may name.
#[derive(Debug, Clone, Copy, Default)]
pub struct UntilArg<'a> {
    pub trigger: Option<&'a str>,
    pub hosts: &'a [String],
}

/// Set `new` on `ticket`, and what the stop's output says of it. For the
/// transaction that records the stop.
fn set_until(
    store: &Store,
    ticket: TicketId,
    by: &str,
    new: &crate::store::Until,
) -> Result<String, StoreError> {
    let line = format!(
        "{ticket} unparks when {}",
        crate::store::shown_trigger(&new.trigger)
    );
    Ok(match store.set_until(ticket, by, new)? {
        Some(old) => format!("{line}, in place of {}", crate::store::shown_trigger(&old)),
        None => line,
    })
}

/// What a stop's output says of the pending `--until` it kept.
fn kept_until(store: &Store, ticket: TicketId) -> Result<Option<String>, StoreError> {
    Ok(store.pending_until(ticket)?.map(|trigger| {
        let shown = crate::store::shown_trigger(&trigger);
        format!("{ticket} still unparks when {shown}")
    }))
}

/// How one job's stop went (`yard job stop`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobStop {
    /// The runner stopped it, or it no longer runs.
    Stopped,
    /// Nothing runs it, for the reason given: the host has no such job, or
    /// its lease ended while it was unreachable (worker.md section 5). The
    /// stop ends it in the store as lost.
    Gone(String),
}

/// `yard job stop`: for each job of `ticket` that has not ended, `stop` it
/// by key and, once that succeeds, append `job.stopped`. The check that the
/// job has not ended and the append are one transaction. A job whose stop
/// fails records nothing, and the loop goes on to the next; the first
/// failure is returned once all were tried. Each event is written when the
/// loop reaches its job, so a process that dies mid-loop leaves the later
/// jobs unfinished in the record. A job that ended before its stop began
/// gets no event: the output names it and the command fails. One that ended
/// after the stop began is taken as ended by it, and is recorded. A job
/// whose stop finds it [`JobStop::Gone`] is also ended in the store, failed
/// as lost, so no later pass waits on it (t-857). A job an earlier
/// `job.stopped` names that the store never ended is ended lost with no
/// second event (t-888); a ticket whose newest job an earlier stop stopped
/// and that has none running has nothing to stop, and that is no error.
///
/// `why` is required. `state` is what the worktree held, read before any
/// stop: each `job.stopped` records it with `why`. Once a stop is recorded
/// the role the ticket parks `stopped` for (parks.md) gets a `report` from
/// `by` with the reason, unless `by` is that role.
///
/// `until` is checked and held before anything stops, and set in the
/// transaction of the first `job.stopped`, or before the loop on a ticket an
/// earlier stop left stopped: a process that dies leaves no recorded stop
/// without it (parks.md section 2, "A stop can say when to unpark").
pub fn stop_jobs(
    store: &Store,
    ticket: TicketId,
    by: &Option<String>,
    why: &str,
    until: UntilArg<'_>,
    state: Option<WorktreeState>,
    stop: &dyn Fn(&str) -> Result<JobStop, ConductorError>,
) -> Result<Output, CliError> {
    let by = named(by)?;
    let why = stop_why(why)?;
    let new = match until.trigger {
        Some(_) if by == crate::store::OWNER || by == "admin" => {
            return Err(CliError::Usage(
                "--until is for a role: the owner stops without it; nothing was stopped"
                    .to_string(),
            ));
        }
        Some(written) => Some(store.check_until(ticket, by, written, until.hosts)?),
        None => None,
    };
    let jobs = store.unfinished_jobs(ticket)?;
    let already = store.stopped_job_ids(ticket)?;
    if jobs.is_empty() {
        return already_stopped(store, ticket, by, new.as_ref(), &already);
    }
    let mut lines = Vec::new();
    let mut stopped = Vec::new();
    let mut failed = None;
    let mut ended = false;
    // A job an earlier stop recorded and the store had not ended yet: that
    // stop holds the ticket, so this one says when it unparks too.
    let held = jobs.iter().any(|job| already.contains(&job.id));
    let mut unset = new.as_ref();
    let mut until_line = None;
    if held && let Some(new) = unset.take() {
        until_line = Some(set_until(store, ticket, by, new)?);
    }
    for job in &jobs {
        let began = store.now();
        // A job an earlier stop recorded that the store never ended (its dir
        // or `exit` was gone on its host, so its stop could not finish) ends
        // lost now, with no second `job.stopped`, so no pass reads it again
        // (t-888). Its stop is tried once more, and a failure is only noted.
        if already.contains(&job.id) {
            // A stop that fails says nothing of whether the job still runs:
            // it is not ended then, and the failure is returned.
            if let Err(error) = stop(&job.key) {
                failed.get_or_insert(error);
                continue;
            }
            let none = (None, crate::ports::job_runner::Usage::default());
            store.end_job_unfenced(&job.key, crate::store::LOST_UNREAD, none)?;
            lines.push(format!(
                "job {} of {ticket} was already stopped: it is ended in the store as lost",
                job.id
            ));
            continue;
        }
        let gone = match stop(&job.key) {
            Ok(JobStop::Stopped) => None,
            Ok(JobStop::Gone(why)) => Some(why),
            Err(error) => {
                failed.get_or_insert(error);
                continue;
            }
        };
        let recorded = store.append_unless_ended_before(ticket, job.id, began, || {
            if let Some(new) = unset.take() {
                until_line = Some(set_until(store, ticket, by, new)?);
            }
            let event = Event::JobStopped {
                job: job.id,
                by: by.to_string(),
                why: Some(why.to_string()),
                head: state.as_ref().map(|state| state.head.clone()),
                uncommitted: state
                    .as_ref()
                    .map(|state| state.uncommitted.clone())
                    .unwrap_or_default(),
            };
            Ok(event.to_row()?)
        })?;
        if recorded {
            lines.push(format!(
                "stopped {} job {} of {ticket}; its pass parks it",
                job.kind, job.id
            ));
            if let Some(gone) = gone {
                let none = (None, crate::ports::job_runner::Usage::default());
                store.end_job_unfenced(&job.key, &format!("lost: {gone}"), none)?;
                lines.push(format!(
                    "{gone}: job {} is ended in the store as lost",
                    job.id
                ));
            }
            stopped.push(job);
        } else {
            let result = match store
                .jobs(ticket)?
                .iter()
                .find(|row| row.id == job.id)
                .and_then(|row| row.state)
            {
                Some(JobState::Succeeded) => "succeeded",
                Some(JobState::Failed) => "failed",
                None => "unknown",
            };
            lines.push(format!(
                "job {} had already ended ({result}); not stopped",
                job.id
            ));
            ended = true;
        }
    }
    let stopped_ids: Vec<JobId> = stopped.iter().map(|job| job.id).collect();
    if let Some(new) = unset {
        store.discard_until(new)?;
    } else if until_line.is_some() {
        lines.extend(until_line);
    } else if !stopped_ids.is_empty() || held {
        lines.extend(kept_until(store, ticket)?);
    }
    let warning = report_recorded_stop(store, ticket, by, why, &stopped_ids);
    if let Some(error) = failed {
        if lines.is_empty() {
            return Err(error.into());
        }
        lines.extend(warning);
        lines.push(error.to_string());
        return Err(CliError::Service(lines.join("\n")));
    }
    if ended {
        lines.extend(warning);
        return Err(CliError::Service(lines.join("\n")));
    }
    let mut output = Output::new(stopped, lines.join("\n"))?;
    output.notes.extend(warning);
    Ok(output)
}

/// `yard job stop` of a ticket with no job running: when an earlier stop
/// stopped its newest job, that job is gone already and the stop succeeds
/// with a note, recording nothing (t-888). Else it is an error.
fn already_stopped(
    store: &Store,
    ticket: TicketId,
    by: &str,
    new: Option<&crate::store::Until>,
    already: &[JobId],
) -> Result<Output, CliError> {
    let newest = store.jobs(ticket)?.into_iter().last();
    match newest {
        Some(job) if already.contains(&job.id) => {
            let mut text = format!(
                "job {} of {ticket} is already stopped; nothing to stop",
                job.id
            );
            // A new `--until` is for a ticket that stop still holds.
            let line = if let Some(new) = new {
                let rows = store.newest_named(
                    ticket,
                    &["job.stopped", "unparked", "close.requested"],
                    i64::MAX,
                )?;
                let stopped = rows.iter().rposition(|row| row.name == "job.stopped");
                if stopped.is_none_or(|at| {
                    rows[at..]
                        .iter()
                        .any(|row| crate::dispatcher::RELEASES.contains(&row.name.as_str()))
                }) {
                    store.discard_until(new)?;
                    return Err(CliError::Service(format!(
                        "{ticket} is not parked by a stop, so --until was not set"
                    )));
                }
                Some(set_until(store, ticket, by, new)?)
            } else {
                kept_until(store, ticket)?
            };
            if let Some(line) = line {
                text = format!("{text}\n{line}");
            }
            let mut output = Output::new(Vec::<crate::store::Job>::new(), text)?;
            output
                .notes
                .push(format!("{ticket}: job {} was stopped before", job.id));
            Ok(output)
        }
        _ => {
            if let Some(new) = new {
                store.discard_until(new)?;
            }
            Err(CliError::Service(format!("{ticket} has no job running")))
        }
    }
}

/// `yard set` and `yard settings`, as `by` (`docs/design/settings.md`).
/// yardd's own config is the file's: the value in force is read from the
/// store at each use.
pub(crate) fn settings_command(
    command: &Command,
    store: &Store,
    config: &Config,
    by: &str,
) -> Result<Output, CliError> {
    match command {
        Command::Set(SetArgs {
            key,
            value,
            clear,
            dry_run,
            decision,
            why,
        }) => {
            let value = (!clear).then_some(value.as_deref()).flatten();
            if *dry_run {
                let (old, new) = crate::settings::dry_run(config, store, key, value, by)?;
                let needed = crate::settings::decision_needed(config, store, key, value, by)?;
                let text = format!(
                    "{old}\n{new}{}",
                    if needed {
                        "\nthis change will need --decision"
                    } else {
                        ""
                    }
                );
                return Output::new(
                    serde_json::json!({"old": old, "new": new, "decision_required": needed}),
                    text,
                );
            }
            let why = why.as_deref().unwrap_or_default();
            let event =
                crate::settings::set_decided(config, store, key, value, (by, why), *decision)?;
            let text = match value {
                Some(_) => format!(
                    "{key} = {}: the next use takes it",
                    event.payload["to"].as_str().unwrap_or_default()
                ),
                None => format!("{key}: the file's value is back in force"),
            };
            Output::new(&event.payload, text)
        }
        _ => {
            let rows = crate::settings::view(config, store)?;
            let text = crate::settings::text(&rows, store.now());
            Output::new(&rows, text)
        }
    }
}

/// Set the `by` a command's record carries to `name`: where the caller gave
/// none, or with `overwrite` whatever the caller gave.
pub fn set_by(command: &mut Command, name: &str, overwrite: bool) {
    if let Some(by) = by_of(command)
        && (overwrite || by.is_none())
    {
        *by = Some(name.to_string());
    }
}

/// The log of a check a placement ended.
const SUPERSEDED: &str = "discarded: the ticket was placed back at a step that writes code";

/// End each check of `ticket` a placement superseded that has not ended.
/// `withdraw` takes its key out of the build queues and says whether it holds
/// a slot: one that never started is only ended. `stop` stops any other where
/// it runs; one it cannot stop is left unfinished and goes to `failed`.
/// Returns the checks found, whose slots the caller frees. No `job.stopped`
/// is written, so nothing parks.
pub(crate) fn end_superseded_checks(
    store: &Store,
    ticket: TicketId,
    withdraw: &dyn Fn(&str) -> bool,
    stop: &dyn Fn(&str) -> Result<(), ConductorError>,
    failed: &dyn Fn(&str, &ConductorError),
) -> Result<Vec<crate::store::Job>, StoreError> {
    let superseded = store.superseded_checks(ticket)?;
    let mut checks = store.unfinished_jobs(ticket)?;
    checks.retain(|job| superseded.contains(&job.id));
    for job in &checks {
        let held = withdraw(&job.key);
        if (held || job.handle.is_some())
            && let Err(error) = stop(&job.key)
        {
            failed(&job.key, &error);
            continue;
        }
        store.end_job_unfenced(&job.key, SUPERSEDED, (None, Default::default()))?;
    }
    Ok(checks)
}
