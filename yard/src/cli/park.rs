//! The park commands: `yard unpark` (with or without a decision), `settle`, and
//! the checks on their flags and stdin. Unparking to a model is in `park/model.rs`.
//!
//! Edit it for: A change to what `yard unpark` or `yard settle` accepts or
//! records.

use super::*;

mod model;
pub(super) use model::unpark_to_model;

/// Refuse a role's `command` given no reason (console-api.md, "A ruling").
/// The owner and admin are no role and may give none.
pub(super) fn ruling_given(
    config: &Config,
    by: &str,
    command: &str,
    given: bool,
) -> Result<(), CliError> {
    if given || !config.role_names().contains(&by) {
        return Ok(());
    }
    Err(CliError::Usage(format!(
        "a role's {command} needs --ruling: the reason, in one line"
    )))
}

/// The ruling `--ruling` or `--ruling-file` gives, trimmed: at most
/// `NOTE_MAX` characters as given, and not blank. `None` when neither is
/// given.
pub(super) fn ruling_text(
    ruling: Option<&str>,
    file: Option<&Path>,
    stdin: &mut dyn Read,
) -> Result<Option<String>, CliError> {
    let text = match (ruling, file) {
        (Some(ruling), _) => ruling.to_string(),
        (None, Some(path)) => read_text(path, stdin)?,
        (None, None) => return Ok(None),
    };
    // The limit is on the text as given, whitespace included.
    if text.chars().count() > NOTE_MAX {
        return Err(CliError::Service(format!(
            "the ruling is over {NOTE_MAX} characters"
        )));
    }
    let ruling = text.trim();
    if ruling.is_empty() {
        return Err(CliError::Service("the ruling is blank".to_string()));
    }
    Ok(Some(ruling.to_string()))
}

pub(super) fn unpark_command(
    command: &Command,
    store: &Store,
    config: &Config,
    stdin: &mut dyn Read,
    (guard, on_base): (Guard<'_>, OnBase<'_>),
) -> Result<Output, CliError> {
    let Command::Unpark(UnparkArgs {
        ticket,
        by,
        ruling,
        ruling_file,
        doc,
        body,
        not_a_gap,
        ci_job,
        waive_proof,
        recheck,
        why,
        ..
    }) = command
    else {
        return Err(not_this_command(command));
    };
    let by = named(by)?;
    check_unpark_flags(command)?;
    // A bare unpark's `--why` is its reason (identities.md section 5). A
    // `workflow_edit` park's bare unpark records the push the role made,
    // and needs none (parks.md section 3b, t-1061), nor does a
    // `plan_review` park's, which accepts the plan (t-1260).
    let reason = ruling.is_some() || ruling_file.is_some() || why.is_some();
    let reason = reason || store.parked_workflow_edit(*ticket)?;
    let reason = reason || store.parked_plan_review(*ticket)?;
    ruling_given(config, by, "unpark", reason)?;
    if let Some(doc) = doc {
        doc_path(doc)?;
    }
    both_stdin(ruling_file.as_deref(), body.as_deref())?;
    if *not_a_gap && ruling.is_none() && ruling_file.is_none() {
        return Err(CliError::Usage("--not-a-gap needs --ruling".to_string()));
    }
    let ruling = match (ruling, ruling_file.as_deref()) {
        (Some(ruling), _) => ruling.clone(),
        (None, Some(path)) => read_text(path, stdin)?,
        (None, None) if doc.is_some() => {
            return Err(CliError::Usage("--doc needs --ruling".to_string()));
        }
        (None, None) => {
            let row = store.unpark_why(*ticket, by, *recheck, why.as_deref(), guard)?;
            let text = event_line(&row);
            return Output::new(row, text);
        }
    };
    // The limit is on the text as given, whitespace included.
    if ruling.chars().count() > NOTE_MAX {
        return Err(CliError::Service(format!(
            "the ruling is over {NOTE_MAX} characters"
        )));
    }
    let ruling = ruling.trim();
    if ruling.is_empty() {
        return Err(CliError::Service("the ruling is blank".to_string()));
    }
    let body = match body {
        Some(path) => {
            let body = read_text(path, stdin)?;
            if body.trim().is_empty() {
                return Err(CliError::Service("the new body is blank".to_string()));
            }
            Some(body)
        }
        None => None,
    };
    // The document must have settled the question before the
    // ticket's change: a file on the base branch, not the lane's.
    if *not_a_gap {
        let doc = doc.as_deref().unwrap_or_default();
        let repo = store.ticket(*ticket)?.repo;
        if !on_base(&repo, doc)? {
            return Err(CliError::Service(format!(
                "--not-a-gap: {doc} is not a file on {repo}'s base branch, \
                 so it did not settle the question before this change"
            )));
        }
    }
    // After a brake or a CI failure, one fix round runs with the
    // ruling; on a `spec_gap` park it answers the open gaps.
    let ruled = crate::store::Ruled {
        kind: crate::store::DecisionKind::Role,
        ruling,
        doc: doc.as_deref(),
        body: body.as_deref(),
        not_a_gap: *not_a_gap,
        proof: match (ci_job, waive_proof) {
            (Some(job), _) => Some(crate::store::Proof::CiJob(job)),
            (None, true) => Some(crate::store::Proof::Waived),
            (None, false) => None,
        },
    };
    let decision = store.unpark_with_ruling_rechecking(*ticket, by, ruled, *recheck, guard)?;
    let text = format!("{} recorded; {ticket} may run again", decision.name());
    Output::new(decision, text)
}

pub(super) fn decision_record(
    command: &Command,
    store: &Store,
    config: &Config,
) -> Result<Output, CliError> {
    let Command::Decision {
        command:
            DecisionCommand::Record {
                owner_said,
                said_at,
                asked,
                covers,
                life,
                ends_when,
                keep_list,
                for_roles,
                title,
                ticket,
                topic,
                by,
            },
    } = command
    else {
        return Err(not_this_command(command));
    };
    let by = named(by)?;
    let said_at = owner_said_at(store, config, by, said_at)?;
    let (life, until) = parse_life(life).map_err(CliError::Usage)?;
    if ends_when.is_some() && life != crate::store::Life::Standing {
        return Err(CliError::Usage(
            "--ends-when goes with --life standing only".into(),
        ));
    }
    for (flag, text) in [("--asked", asked), ("--covers", covers)] {
        if text.trim().is_empty() {
            return Err(CliError::Usage(format!("{flag} is blank")));
        }
    }
    let roles = config.role_names();
    if let Some(role) = for_roles
        .iter()
        .find(|role| !roles.contains(&role.as_str()))
    {
        return Err(CliError::Usage(format!(
            "--for {role}: not a role; the roles are {}",
            roles.join(", ")
        )));
    }
    let keep_list = keep_list
        .as_deref()
        .map(crate::store::KeepItem::parse)
        .transpose()
        .map_err(CliError::Usage)?;
    let mut named_roles: Vec<String> = Vec::new();
    for role in for_roles {
        if !named_roles.contains(role) {
            named_roles.push(role.clone());
        }
    }
    let decision = store.record_owner_said_with(
        &OwnerSaid {
            ticket: *ticket,
            topic: *topic,
            text: owner_said,
            recorded_by: by,
            said_at,
        },
        &crate::store::Terms {
            asked: Some(asked),
            covers: Some(covers),
            life,
            until,
            ends_when: ends_when.as_deref(),
            keep_list,
            for_roles: named_roles,
            title: title.as_deref(),
        },
    )?;
    let answer = store.session_answer(decision)?;
    let mut text = format!(
        "{} recorded as the owner's answer: {}, {}",
        answer.decision.name(),
        answer.record.life_line(),
        answer.state.word()
    );
    if answer.record.recorder_only {
        text.push_str(&format!("; {}", crate::store::recorder_only_note(by)));
    }
    Output::new(answer, text)
}

pub(super) fn settle_command(
    command: &Command,
    store: &Store,
    config: &Config,
) -> Result<Output, CliError> {
    let Command::Settle(SettleArgs {
        ticket,
        by,
        findings,
        ruling,
    }) = command
    else {
        return Err(not_this_command(command));
    };
    let by = named(by)?;
    ruling_given(config, by, "settle", ruling.is_some())?;
    let ruling = ruling.as_deref().map(str::trim);
    if ruling.is_some_and(str::is_empty) {
        return Err(CliError::Service("the ruling is blank".to_string()));
    }
    let findings: Vec<FindingId> = findings.iter().copied().map(FindingId).collect();
    let event = Event::FindingsSettled {
        findings: findings.clone(),
        by: by.to_string(),
        cause: Some(crate::store::Cause::Disputed),
        ruling: ruling.map(str::to_string),
    };
    let settled = event.to_row()?;
    let settle = event;
    // A settle that leaves no open finding lifts a `round_limit` or
    // `surveyor` park, and one that leaves no stuck finding a
    // `finding_stuck` park (D-129-1): `unparked` by `by` follows the
    // settle, so the dispatcher runs the ticket again from where its
    // events put it. Any other stop stays the last record. `held`
    // says what still holds a stop the settle does not lift.
    let mut held: Option<String> = None;
    let mut lifted = false;
    let stop = |left: bool| {
        // This check runs inside the settle's transaction.
        let Some(stop) = store
            .kept_stop(*ticket)
            .map_err(|error| error.to_string())?
        else {
            return Ok(None);
        };
        let last = &stop.row;
        let event = Event::from_row(last).map_err(|error| format!("{ticket}'s record: {error}"))?;
        let kept = Some((last.name.clone(), last.payload.clone()));
        let Event::Parked(report) = event else {
            held = Some(format!("{ticket} stays stopped by {}", last.name));
            return Ok(kept);
        };
        let reason = last.payload["reason"].as_str().unwrap_or("?").to_string();
        let still = match report.reason {
            ParkReason::RoundLimit | ParkReason::Surveyor => {
                left.then_some("an open finding is left")
            }
            ParkReason::FindingStuck | ParkReason::SpecGap => {
                let kept_state = match store.kept(*ticket) {
                    Ok(kept) => match kept.state {
                        Ok(state) => Some(state),
                        Err(crate::store::StoreError::BadEvent { .. }) => None,
                        Err(error) => return Err(error.to_string()),
                    },
                    Err(crate::store::StoreError::StateNotReady { .. }) => None,
                    Err(error) => return Err(error.to_string()),
                };
                let mut state = match kept_state {
                    Some(state) => state,
                    None => {
                        // Match the previous lenient interpretation for a ticket
                        // whose projection cannot be read.
                        let mut state = crate::ticket_state::position::EventState::default();
                        for row in store.events(*ticket).map_err(|error| error.to_string())? {
                            state.advance(&Event::from_row(&row).unwrap_or(Event::Other {
                                name: row.name,
                                payload: row.payload,
                            }));
                        }
                        state
                    }
                };
                state.advance(&settle);
                let facts = state.facts;
                if report.reason == ParkReason::SpecGap {
                    (!facts.spec_gaps().is_empty()).then_some("a spec gap is left")
                } else {
                    (!facts.stuck().is_empty()).then_some("a stuck finding is left")
                }
            }
            _ => Some("a settle does not release this park"),
        };
        match still {
            Some(why) => {
                held = Some(format!("{ticket} stays parked {reason}: {why}"));
                Ok(kept)
            }
            None => {
                lifted = true;
                let unparked = json!({ "by": by });
                Ok(Some((crate::dispatcher::UNPARKED.to_string(), unparked)))
            }
        }
    };
    let decision =
        store.settle_findings_with_ruling(*ticket, &findings, stop, ruling, by, &settled)?;
    let mut text = match &decision {
        Some(decision) => format!("{} recorded; findings settled on {ticket}", decision.name()),
        None => format!("findings settled on {ticket}"),
    };
    if lifted {
        text.push_str(&format!("; {ticket} may run again"));
    } else if let Some(held) = held {
        text.push_str(&format!("; {held}"));
    }
    Output::new(decision, text)
}

/// For an activation's `yard read --decisions`, in any form: the `repo`
/// decisions recorded in any repo since it last read decisions, marked new,
/// with its `seen_at` moved to now (roles.md section 5). Empty for any
/// other caller.
pub(super) fn new_decisions(store: &Store) -> Result<Vec<String>, CliError> {
    Ok(crate::brief::new_repo_decision_lines(
        &store.read_new_decisions()?,
    ))
}

/// The body of a capture ticket: the taker's `body`, then the parent's id,
/// `Refs #<issue>` and what its diagnoses ruled out (move.md, section 4a).
pub(super) fn capture_body(body: &str, parent: &Ticket, ruled_out: &[String]) -> String {
    let mut text = format!(
        "{}\n\nCaptures evidence for {}.",
        body.trim_end(),
        parent.id
    );
    if let Some(issue) = parent.github_issue {
        text.push_str(&format!("\n\nRefs #{issue}"));
    }
    text.push_str("\n\nRuled out by its diagnoses:");
    if ruled_out.is_empty() {
        text.push_str(" nothing recorded.");
    }
    for cause in ruled_out {
        text.push_str(&format!("\n- {cause}"));
    }
    text
}

/// `Ok` when `ticket`'s open park, in its record `rows`, is
/// `cause_not_found`.
pub(super) fn cause_not_found_parked(ticket: TicketId, rows: &[EventRow]) -> Result<(), String> {
    match crate::store::open_stop(rows).map(|at| Event::from_row(&rows[at])) {
        Some(Ok(Event::Parked(report))) if report.reason == ParkReason::CauseNotFound => Ok(()),
        _ => Err(format!(
            "{ticket} is not parked `cause_not_found`: a capture rules on a diagnosis that \
             found no cause"
        )),
    }
}

/// Why `yard diagnose again` may not run on `ticket`: its last open stop is
/// not a `cause_not_found` park, the record holds a
/// `diagnose.again` already, or the `diagnose` step's `deep` list is the list
/// the first diagnosis used, so a second run would take the same models
/// (review-rounds.md, section 2b; D-155-1).
pub(super) fn diagnose_again_refusal(
    store: &Store,
    config: &Config,
    ticket: TicketId,
) -> Result<(), String> {
    let facts = store
        .facts(ticket)
        .map_err(|error| format!("{ticket}'s record: {error}"))?;
    let rows = store
        .events_named(
            ticket,
            &["diagnose.again", "diagnose.done", "job.model_picked"],
        )
        .map_err(|error| error.to_string())?;
    let events = rows
        .iter()
        .map(Event::from_row)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("{ticket}'s record: {error}"))?;
    // The latest stop nothing released: a tier change after it leaves it open.
    let stop: Vec<_> = store
        .kept_stop(ticket)
        .map_err(|error| error.to_string())?
        .into_iter()
        .map(|stop| stop.row)
        .collect();
    if cause_not_found_parked(ticket, &stop).is_err() {
        return Err(format!(
            "{ticket} is not parked `cause_not_found`: only a diagnosis that found no cause runs again"
        ));
    }
    if events
        .iter()
        .any(|event| matches!(event, Event::DiagnoseAgain { .. }))
    {
        return Err(format!(
            "{ticket}'s diagnosis already ran again once: rule with `yard unpark {ticket} \
             --ruling <cause>`, or close it with `yard ticket close {ticket} --reason <why>`"
        ));
    }
    let first = events.iter().find_map(|event| match event {
        Event::Diagnosed { job, .. } => Some(*job),
        _ => None,
    });
    let diagnose = &config.models.diagnose;
    // The list the first job walked, as its pick recorded it: the configured
    // lists may have changed since. Effort is left out, since a bigger model
    // is what a second run is for, not a higher effort on the same one.
    let walked: Option<Vec<(String, String)>> = first.and_then(|job| {
        events.iter().rev().find_map(|event| match event {
            Event::JobModelPicked { job: id, list, .. } if *id == job && !list.is_empty() => Some(
                list.iter()
                    .map(|entry| (entry.model.clone(), entry.provider.clone()))
                    .collect(),
            ),
            _ => None,
        })
    });
    let walked = match walked {
        Some(list) => list,
        None => {
            // A job recorded before its list was kept used the list of the
            // tier it recorded, as configured now; before its tier was kept,
            // the ticket's tier.
            let recorded = match first {
                Some(job) => store
                    .jobs(ticket)
                    .map_err(|error| error.to_string())?
                    .into_iter()
                    .find(|row| row.id == job)
                    .and_then(|row| row.tier),
                None => None,
            };
            let used = match recorded {
                Some(tier) => tier,
                None => {
                    let set = store
                        .ticket(ticket)
                        .map_err(|error| error.to_string())?
                        .tier;
                    facts.tier(set)
                }
            };
            models_of(diagnose.get(used))
        }
    };
    let same = models_of(diagnose.get(Tier::Deep)) == walked;
    if same {
        return Err(format!(
            "no deep diagnose list is configured: the `deep` list of `[models.diagnose]` is the \
             one {ticket}'s diagnosis used. Configure `[models.diagnose]` by tier, or use one of \
             the park's other two moves: `yard unpark {ticket} --ruling <cause>` or `yard ticket \
             close {ticket} --reason <why>`"
        ));
    }
    Ok(())
}

/// The `(model, provider)` of each entry of a model list, effort left out.
pub(super) fn models_of(list: &[crate::config::Model]) -> Vec<(String, String)> {
    list.iter()
        .map(|entry| (entry.model.clone(), entry.provider()))
        .collect()
}

/// When the owner said an answer `by` records with `--owner-said`: the
/// `--said-at` given, or now. Refused unless `by` is a configured role: a
/// lane, a worker, admin and `--direct` record no owner answer
/// (`docs/design/identities.md`, section 4a). A time more than a minute
/// ahead of yardd's clock is refused.
/// `--life`: `once`, `standing`, or `until:<time>` with the time as
/// `--said-at` takes it.
pub(super) fn parse_life(text: &str) -> Result<(crate::store::Life, Option<Timestamp>), String> {
    use crate::store::Life;
    match text {
        "once" => Ok((Life::Once, None)),
        "standing" => Ok((Life::Standing, None)),
        _ => match text.strip_prefix("until:") {
            Some(time) => crate::store::parse_said_at(time)
                .map(|at| (Life::Until, Some(at)))
                .map_err(|error| error.replace("--said-at", "--life until:")),
            None => Err(format!(
                "--life {text:?}: write once, until:<time> or standing"
            )),
        },
    }
}

pub(super) fn owner_said_at(
    store: &Store,
    config: &Config,
    by: &str,
    said_at: &Option<String>,
) -> Result<Timestamp, CliError> {
    if !config.role_names().contains(&by) {
        return Err(CliError::Service(format!(
            "{by} may not record an owner answer: only a role records what the owner said in \
             its own session"
        )));
    }
    let now = store.now();
    let at = match said_at {
        Some(text) => crate::store::parse_said_at(text).map_err(CliError::Usage)?,
        None => now,
    };
    if at.0 > now.0 + crate::store::SAID_AT_SLACK_MS {
        return Err(CliError::Usage(format!(
            "--said-at {} is in the future: the owner has not said it yet",
            said_at.as_deref().unwrap_or_default()
        )));
    }
    Ok(at)
}

/// `yard unpark --override --decision <D> [--ran]`: see
/// [`Store::unpark_override`]. `pushed` is the paths the commits a `--ran`
/// push would push change, or why they could not be read; `read_park` is the
/// `seq` of the park they were read for.
pub(crate) fn unpark_override(
    store: &Store,
    config: &Config,
    (ticket, by): (TicketId, &str),
    (decision, ran_as, read_park): (&Option<String>, Option<&str>, Option<i64>),
    ran: bool,
    pushed: &Result<Vec<String>, String>,
    guard: Guard<'_>,
) -> Result<Output, CliError> {
    let decision = decision
        .as_deref()
        .ok_or_else(|| CliError::Usage("give --decision".to_string()))?;
    let roles = config.role_names();
    let request = crate::store::OverrideRequest {
        by,
        decision,
        ran,
        ran_as,
        read_park,
        roles: &roles,
    };
    let row = store.unpark_override(ticket, &request, pushed, guard)?;
    let text = match ran {
        true => format!("{by} ran the refused command under {decision}; {ticket} may go on"),
        false => format!(
            "{ticket} may run again: its next job runs the refused command once, under {decision}"
        ),
    };
    Output::new(row, text)
}

/// A `yard unpark --doc` path: relative, non-empty, and with no `..`. Only
/// `--not-a-gap` asks that it be on the base branch (review-rounds.md, 1f).
pub(super) fn doc_path(doc: &str) -> Result<(), CliError> {
    let path = Path::new(doc);
    let parent = path
        .components()
        .any(|part| part == std::path::Component::ParentDir);
    if doc.trim().is_empty() || path.has_root() || path.is_absolute() || parent {
        return Err(CliError::Usage(format!(
            "--doc {doc:?} is not a path inside the repo: give a relative path with no `..`"
        )));
    }
    Ok(())
}

/// A file's text, or stdin's when the path is `-`.
/// `yard unpark` reads one of its ruling file and its new body from stdin
/// at most.
/// The flag combinations of `yard unpark` that clap refuses. A socket
/// request skips clap, so the server and the store run this too, before any
/// dispatch: `--override` takes no ruling, doc, body or `--not-a-gap`, and
/// a body changes the ticket only with a ruling to record why
/// (review-rounds.md, section 1g). `--ci-job` and `--waive-proof` each need
/// a ruling, never come together, and a CI job's name is checked
/// (section 2c).
pub(crate) fn check_unpark_flags(command: &Command) -> Result<(), CliError> {
    let Command::Unpark(UnparkArgs {
        overrides,
        ruling,
        ruling_file,
        doc,
        body,
        not_a_gap,
        ci_job,
        waive_proof,
        recheck,
        model,
        why,
        ..
    }) = command
    else {
        return Ok(());
    };
    // A socket request skips clap: `--why` is a bare unpark's alone.
    if why.is_some() && (*overrides || ruling.is_some() || ruling_file.is_some()) {
        return Err(CliError::Usage(
            "--why takes no --override, --ruling or --ruling-file: a ruling says why".to_string(),
        ));
    }
    let ruled = ruling.is_some() || ruling_file.is_some();
    let proof = ci_job.is_some() || *waive_proof;
    // A socket request skips clap: `--model` takes a ruling, and no other
    // decision's flag.
    if model.is_some()
        && (*overrides || doc.is_some() || body.is_some() || *not_a_gap || proof || *recheck)
    {
        return Err(CliError::Usage(
            "--model takes no --override, --doc, --body, --not-a-gap, --ci-job, --waive-proof \
             or --recheck"
                .to_string(),
        ));
    }
    if *overrides && (ruled || doc.is_some() || body.is_some() || *not_a_gap || proof || *recheck) {
        return Err(CliError::Usage(
            "--override takes no --ruling, --ruling-file, --doc, --body, --not-a-gap, --ci-job, \
             --waive-proof or --recheck"
                .to_string(),
        ));
    }
    if body.is_some() && !ruled {
        return Err(CliError::Usage("--body needs --ruling".to_string()));
    }
    if ci_job.is_some() && *waive_proof {
        return Err(CliError::Usage(
            "give one of --ci-job and --waive-proof, not both".to_string(),
        ));
    }
    if proof && !ruled {
        return Err(CliError::Usage(
            "--ci-job and --waive-proof need --ruling".to_string(),
        ));
    }
    if let Some(name) = ci_job {
        parse_ci_job(name).map_err(CliError::Usage)?;
    }
    Ok(())
}

pub(super) fn both_stdin(ruling: Option<&Path>, body: Option<&Path>) -> Result<(), CliError> {
    let stdin = Some(Path::new("-"));
    match ruling == stdin && body == stdin {
        true => Err(CliError::Usage(
            "--ruling-file and --body cannot both read stdin".to_string(),
        )),
        false => Ok(()),
    }
}
