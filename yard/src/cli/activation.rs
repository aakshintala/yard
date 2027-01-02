//! The `yard activation` commands: an activation's lines, `activation cost`,
//! and `restore`, which puts an activation's brief back after a compaction.
//!
//! Edit it for: A change to what `yard activation` prints or does.

use super::thread_costs::thread_cost_lines;
use super::*;
use crate::values::host_names::shown_host;

/// One role's fresh-activation call-1 cache-write measurement.
fn call1_line(role: &str, hours: u32, average: Option<f64>, count: i64) -> String {
    let average = average.map_or_else(|| "-".to_string(), |n| format!("{n:.1}"));
    format!(
        "{role} fresh activations, last {hours}h: call-1 cache write average {average} tokens ({count} counted)"
    )
}

/// The requests that kept a role's fixed part cached that day: no
/// activations, so their cost has a line of its own.
pub fn warmup_line(day: &crate::store::WarmupDay) -> String {
    let cost = day
        .cost_usd
        .map_or_else(|| "-".to_string(), |cost| format!("${cost:.4}"));
    format!(
        "{} {} cache warm-ups {} failed {} cost {cost}",
        day.role, day.day, day.sent, day.failed
    )
}

/// One line of `yard activation cost`: the activations' figures, then the
/// long session's recorded day. An unknown figure prints as `-`.
pub(crate) fn cost_line(day: &crate::store::CostDay) -> String {
    let n = |figure: Option<i64>| figure.map_or("-".to_string(), |figure| figure.to_string());
    let usd = |cost: Option<f64>| cost.map_or("-".to_string(), |cost| format!("${cost:.2}"));
    let session = match &day.session {
        Some(session) => format!(
            "in {} cache read {} cache write {} out {} wall {} ms {} turns cost {}",
            session.tokens_in,
            session.cache_read,
            session.cache_write,
            session.tokens_out,
            session.wall_ms,
            session.turns,
            usd(session.cost_usd)
        ),
        None => "none recorded".to_string(),
    };
    let late = match day.late_wakes.as_slice() {
        [] => "none".to_string(),
        wakes => wakes
            .iter()
            .map(|wake| format!("A-{} cache write {}", wake.activation, n(wake.cache_write)))
            .collect::<Vec<_>>()
            .join(", "),
    };
    let kinds = match day.cost_by_kind.is_empty() {
        true => "-".to_string(),
        false => day
            .cost_by_kind
            .iter()
            .map(|(kind, cost)| format!("{kind} ${cost:.2}"))
            .collect::<Vec<_>>()
            .join(", "),
    };
    let wake_models = if day.cost_by_wake_model.is_empty() {
        "-".to_string()
    } else {
        day.cost_by_wake_model
            .iter()
            .map(|((wake, model), cost)| format!("{wake} / {model} ${cost:.2}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let by_session = match day.compactions_by_session.as_slice() {
        [] => String::new(),
        each => format!(
            " ({})",
            each.iter()
                .map(|each| match each.session {
                    Some(session) => format!("session {session}: {}", each.compactions),
                    None => format!("no session: {}", each.compactions),
                })
                .collect::<Vec<_>>()
                .join(", ")
        ),
    };
    let park = day
        .park_answer_median_ms
        .map_or("-".to_string(), |ms| format!("{:.0} s", ms / 1000.0));
    let per = match day.activations {
        0 => "-".to_string(),
        n => format!("{:.1}", day.journal_lines as f64 / n as f64),
    };
    format!(
        "{} {}\tactivations {}\tin {} cache read {} cache write {} out {} wall {} ms\t\
         helpers {} tokens in {} jobs ({} with no usage)\t\
         cost {} ({} with no cost)\tunprompted notes {}\tmisses {} by itself, {} by others\t\
         journal {} lines, {per} per activation, {} activations wrote none\t\
         lookups {} searches, {} queries, {} found nothing, {} session shows\t\
         compactions {} in {} sessions{by_session}\tlate wakes {late}\tcost by kind {kinds}\t\
         cost by wake and model {wake_models}\t\
         park to answer median {park}\t\
         improve runs {} tokens, stand-up {} tokens\t\
         long session: {session}",
        day.role,
        day.day,
        day.activations,
        n(day.tokens_in),
        n(day.cache_read),
        n(day.cache_write),
        n(day.tokens_out),
        n(day.wall_ms),
        n(day.delegated_tokens),
        day.delegated_jobs,
        day.delegated_missing,
        usd(day.cost_usd),
        day.cost_missing,
        day.unprompted_notes,
        day.misses_by_role,
        day.misses_by_others,
        day.journal_lines,
        day.journal_none,
        day.searches,
        day.queries,
        day.lookups_empty,
        day.session_shows,
        day.compactions,
        day.sessions,
        day.improve_tokens,
        day.standup_tokens,
    )
}

/// The GitHub API budget left for each App as of `yardd`'s last call that
/// reported one: the model quota and this budget are what the two roles
/// that operate lanes share (roles.md section 1, "Areas").
pub(super) fn github_budget_lines(
    budgets: &[(String, i64, crate::types::Timestamp)],
) -> Vec<String> {
    if budgets.is_empty() {
        return vec!["GitHub API budget: no call has reported one".to_string()];
    }
    budgets
        .iter()
        .map(|(app, remaining, at)| {
            format!(
                "GitHub API budget of App {app}: {remaining} requests left as of {}",
                crate::store::shown_at(*at)
            )
        })
        .collect()
}

/// One day of `yard activation cost --quality`: a heading line, then each
/// figure with the ids it counted.
pub(super) fn quality_lines(day: &crate::store::QualityDay) -> String {
    let ids = |ids: &[String]| match ids {
        [] => String::new(),
        ids => format!(": {}", ids.join(" ")),
    };
    let median = day
        .rounds_median
        .map_or("-".to_string(), |median| format!("{median}"));
    let counted: Vec<String> = day
        .rounds
        .iter()
        .map(|ruling| format!("{} ({})", ruling.id, ruling.rounds))
        .collect();
    let open = match day.rounds_open.as_slice() {
        [] => String::new(),
        open => format!("; open: {}", open.join(" ")),
    };
    format!(
        "{} {}\n\
         \x20 review rounds after a ruling, median {median} of {}{}{open}\n\
         \x20 replaced by another role or the owner within 7 days {}{}\n\
         \x20 replaced by itself (corrections) {}{}\n\
         \x20 replaced by the owner {}{}\n\
         \x20 (decision posts only: a D- ruling has no replace path, so none is counted)\n\
         \x20 objections to its decisions {}{}\n\
         \x20 ratifications with conditions {}{}\n\
         \x20 major decisions replaced after an objection {}{}",
        day.role,
        day.day,
        counted.len(),
        ids(&counted),
        day.replaced.len(),
        ids(&day.replaced),
        day.corrected.len(),
        ids(&day.corrected),
        day.overridden.len(),
        ids(&day.overridden),
        day.objections.len(),
        ids(&day.objections),
        day.conditioned.len(),
        ids(&day.conditioned),
        day.replaced_after_objection.len(),
        ids(&day.replaced_after_objection),
    )
}

/// One line of `yard activation list`.
/// `declared: settled: <why>` or `declared: waiting on <name>: <why>`.
fn declared_line(declared: &crate::store::Declared) -> String {
    let end = match &declared.on {
        Some(name) => format!("waiting on {name}"),
        None => word(&declared.end).unwrap_or_default(),
    };
    let on_post = match declared.post {
        Some(post) => format!(" (passed post {post})"),
        None => String::new(),
    };
    format!("declared: {end}{on_post}: {}", declared.why)
}

pub(crate) fn activation_line(row: &crate::store::Activation) -> String {
    let state = match row.end_reason {
        Some(reason) => format!("ended {}", word(&reason).unwrap_or_default()),
        None => word(&row.state).unwrap_or_default(),
    };
    let tokens = match (&row.usage, row.tokens) {
        (Some(_), _) => " tokens unknown".to_string(),
        (None, Some(tokens)) => format!(" {tokens} tokens"),
        (None, None) => String::new(),
    };
    // Its helper jobs (harness.md section 1), when it started any.
    let delegated = match row.delegated.jobs {
        0 => String::new(),
        _ => format!(" delegated {}", row.delegated.words()),
    };
    // Its declared end (`yard activation end`, or its alias `yard topic
    // pass`), and why.
    let declared = match &row.declared {
        Some(declared) => format!(" {}", declared_line(declared)),
        None => String::new(),
    };
    // `yard activation end --waiting-on`: the ticket its park waits on.
    let wait = match &row.wait {
        Some(wait) => format!(" waiting on {}: {}", wait.ticket, wait.why),
        None => String::new(),
    };
    let held = match &row.held {
        Some(why) => format!(" held: {why}"),
        None => String::new(),
    };
    format!(
        "A-{} {} {} {}{tokens}{delegated} queued {}{declared}{wait}{held}",
        row.id,
        row.role,
        row.subject,
        state,
        crate::store::shown_at(row.queued_at)
    )
}

/// `yard activation restore`: for the caller's activation, the brief put
/// back after a compaction. `stdin` is the hook's input, or the caller's
/// reading of it (see [`request`]).
pub(super) fn restore_command(
    store: &Store,
    config: &Config,
    stdin: &mut dyn Read,
) -> Result<Output, CliError> {
    let id = store.caller_activation().ok_or_else(|| {
        CliError::Usage("yard activation restore runs from an activation's token".to_string())
    })?;
    let mut input = String::new();
    stdin.read_to_string(&mut input).map_err(CliError::Body)?;
    let hook: Value = match input.trim() {
        "" => Value::Null,
        text => serde_json::from_str(text)
            .map_err(|error| CliError::Usage(format!("the hook's input is not JSON: {error}")))?,
    };
    let (text, shown_seq, fixed_hash) =
        crate::activations::restore(store, config, id).map_err(CliError::Usage)?;
    // What the caller records once the text is out: `yardd` records nothing
    // until then (see [`restored_after`]).
    let (before, after, mark) = crate::activations::compaction_of(&hook);
    Output::raw(
        json!({ "brief": text, "brief_bytes": text.len(), "shown_seq": shown_seq,
                "fixed_hash": fixed_hash, "before": before, "after": after, "mark": mark }),
        text,
    )
}

/// After `yard activation restore` printed its text: the command that
/// records the compaction, built from what `yardd` answered with.
pub fn restored_after(cli: &Cli, output: &Output) -> Option<Cli> {
    let Command::Activation {
        command: ActivationCommand::Restore,
    } = &cli.command
    else {
        return None;
    };
    Some(Cli {
        config: cli.config.clone(),
        json: cli.json,
        direct: cli.direct,
        backup: cli.backup.clone(),
        command: Command::Activation {
            command: ActivationCommand::Restored {
                before: output.value["before"].as_u64(),
                after: output.value["after"].as_u64(),
                mark: output.value["mark"].as_str().map(str::to_string),
                shown_seq: output.value["shown_seq"].as_i64()?,
                fixed_hash: output.value["fixed_hash"].as_str().map(str::to_string),
            },
        },
    })
}

/// `activation hand-up --only` (t-3448): the named reminders, alerts or stopped
/// tickets go to the normal model. A commitment its role closed by reading a
/// helper job is closed already: named here, it is set aside, not refused.
fn hand_up_named(store: &Store, id: i64, why: &str, only: &[String]) -> Result<Output, CliError> {
    let (closed, open): (Vec<&String>, Vec<&String>) = only.iter().partition(|name| {
        name.strip_prefix("C-")
            .and_then(|n| n.parse::<i64>().ok())
            .and_then(|n| store.commitment(n).ok())
            .is_some_and(|commitment| commitment.closed_by_read())
    });
    let already = match closed.is_empty() {
        true => String::new(),
        false => format!(
            "{} closed already: its role read the helper job",
            closed
                .iter()
                .map(|name| name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ),
    };
    if open.is_empty() {
        return Output::new(store.activation(id)?, already);
    }
    let open: Vec<String> = open.into_iter().cloned().collect();
    let whole = store.hand_up_members(id, why, &open)?;
    let mut text = match whole {
        true => format!(
            "A-{id} hands up: {}; a normal-model run follows a clean exit",
            why.trim()
        ),
        false => format!(
            "A-{id} hands up {}: {}; go on with the others",
            open.join(", "),
            why.trim()
        ),
    };
    if !already.is_empty() {
        text = format!("{already}\n{text}");
    }
    Output::new(store.activation(id)?, text)
}

pub(super) fn activation_command(
    command: &ActivationCommand,
    store: &Store,
    config: &Config,
) -> Result<Output, CliError> {
    let (role, subject) = match command {
        ActivationCommand::Brief { role, subject } => (role, subject),
        ActivationCommand::List { role, days } => {
            let since = days.map(|days| {
                crate::types::Timestamp(store.now().0 - i64::from(days) * 24 * 60 * 60 * 1000)
            });
            let rows = store.activations(role.as_deref(), since)?;
            let text = rows
                .iter()
                .map(|row| {
                    Ok(format!(
                        "{}; {}",
                        activation_line(row),
                        store.activation_machine_words(row)?
                    ))
                })
                .collect::<Result<Vec<_>, StoreError>>()?
                .join("\n");
            let values = rows
                .iter()
                .map(|row| store.activation_read(row))
                .collect::<Result<Vec<_>, _>>()?;
            return Output::new(values, text);
        }
        ActivationCommand::Cost {
            role,
            days,
            call1_hours,
            quality,
            day,
            threads,
        } => {
            if day.is_some() && !quality && !threads {
                return Err(CliError::Usage(
                    "--day needs --quality or --threads".to_string(),
                ));
            }
            if *threads && let Some(role) = role {
                let to = match day {
                    Some(day) => store.day_named(day).ok_or_else(|| {
                        CliError::Usage(format!("--day {day} is not a date, YYYY-MM-DD"))
                    })?,
                    None => store.today(),
                };
                if *days == 0 {
                    return Err(CliError::Usage("--days must be at least 1".to_string()));
                }
                let from = store.day_numbered(to.number - i64::from(*days - 1));
                let report = store.thread_costs(role, &from.date(), &to.date())?;
                let text = thread_cost_lines(&report);
                return Output::new(report, text);
            }
            let roles = match role {
                Some(role) => vec![role.as_str()],
                None => config.role_names(),
            };
            if *quality {
                let window = match day {
                    Some(day) => vec![day.clone()],
                    None => store.last_days(*days)?,
                };
                let rows = store.quality_days(&roles, &config.role_names(), &window)?;
                let text = rows
                    .iter()
                    .map(quality_lines)
                    .collect::<Vec<_>>()
                    .join("\n");
                return Output::new(rows, text);
            }
            // The owner's sessions' `yard job run` jobs count under `owner`,
            // which is no role (t-1211).
            let mut roles = roles;
            if role.is_none() {
                roles.push(crate::store::OWNER);
            }
            let rows = store.cost_days(&roles, *days)?;
            let mut lines: Vec<String> = rows.iter().map(cost_line).collect();
            for (name, average, count) in store.call1_cache_write_stats(*call1_hours)? {
                if role.as_ref().is_some_and(|role| role != &name) {
                    continue;
                }
                lines.push(call1_line(&name, *call1_hours, average, count));
            }
            lines.extend(store.warmup_days(&roles, *days)?.iter().map(warmup_line));
            lines.extend(github_budget_lines(&store.github_budgets()?));
            return Output::new(rows, lines.join("\n"));
        }
        ActivationCommand::CompactNote => {
            let text = crate::brief::COMPACT_NOTE.trim_end().to_string();
            return Output::raw(json!({ "note": text }), text);
        }
        ActivationCommand::Restore => {
            return restore_command(store, config, &mut std::io::empty());
        }
        ActivationCommand::Restored {
            before,
            after,
            mark,
            shown_seq,
            fixed_hash,
        } => {
            let id = store.caller_activation().ok_or_else(|| {
                CliError::Usage("a compaction is recorded from an activation's token".to_string())
            })?;
            let hook = json!({ "before": before, "after": after, "mark": mark });
            let added =
                crate::activations::restored(store, id, &hook, *shown_seq, fixed_hash.as_deref())
                    .map_err(CliError::Usage)?;
            return Output::new(json!({ "recorded": added }), String::new());
        }
        ActivationCommand::Show { id } => {
            let row = store.activation(*id)?;
            let mut text = format!(
                "{}; {}",
                activation_line(&row),
                store.activation_machine_words(&row)?
            );
            if let Some(declared) = &row.declared {
                text.push_str(&format!("\n{}", declared_line(declared)));
            }
            if let Some(cost) = store.activation_sweep_cost(&row)? {
                text.push_str(&format!(
                    "\nsweep batch: {} members, ${:.2}",
                    cost.members, cost.cost_usd
                ));
            }
            text.push_str(&format!("\nlog: {}", row.log.as_deref().unwrap_or("-")));
            return Output::new(store.activation_read(&row)?, text);
        }
        ActivationCommand::HandUp {
            why,
            only,
            corrected,
        } => {
            let id = store.caller_activation().ok_or_else(|| {
                CliError::Usage(
                    "yard activation hand-up runs from an activation's token".to_string(),
                )
            })?;
            if !only.is_empty() {
                return hand_up_named(store, id, why, only);
            }
            match corrected {
                true => store.hand_up_corrected(id, why)?,
                false => store.hand_up_activation(id, why)?,
            }
            let text = format!(
                "A-{id} hands up: {}; a normal-model run follows a clean exit",
                why.trim()
            );
            return Output::new(store.activation(id)?, text);
        }
        ActivationCommand::End {
            settled,
            waiting_on,
            why,
        } => {
            let id = store.caller_activation().ok_or_else(|| {
                CliError::Usage("yard activation end runs from an activation's token".to_string())
            })?;
            // `--waiting-on t-<n>` (or a bare `<n>`) is a park's wait on that
            // ticket (D-1174-1); any other name is a declared end.
            if let Some(ticket) = waiting_on
                .as_deref()
                .and_then(|name| parse_ticket(name).ok())
            {
                let wait = store.wait_on_ticket(ticket, why)?;
                let text = format!(
                    "waiting on {}: {}; ends waiting on a clean exit",
                    wait.ticket, wait.why
                );
                return Output::new(wait, text);
            }
            let declare = match (settled, waiting_on) {
                (true, None) => crate::store::Declare::Settled,
                (false, Some(name)) => crate::store::Declare::WaitingOn(name.clone()),
                _ => {
                    return Err(CliError::Usage(
                        "give one of --settled and --waiting-on".to_string(),
                    ));
                }
            };
            let row = store.declare_activation_end(id, &declare, why)?;
            let text = match &row.declared {
                Some(declared) => format!("A-{id} {}", declared_line(declared)),
                None => format!("A-{id}"),
            };
            return Output::new(row, text);
        }
        ActivationCommand::Resume { host: None } => {
            store.resume_activations()?;
            return Output::new(
                serde_json::json!({"resumed": true}),
                "Activations resumed".to_string(),
            );
        }
        ActivationCommand::Resume { host: Some(host) } => {
            store.resume_activations_on(host)?;
            return Output::new(
                serde_json::json!({"resumed": true, "host": host}),
                format!("Activations on {} resumed", shown_host(host)),
            );
        }
        ActivationCommand::Start { role, subject, by } => {
            let subject = crate::store::Subject::parse(subject)?;
            let row = store.start_activation(role, subject, named(by)?)?;
            let text = format!(
                "{}; {}",
                activation_line(&row),
                store.activation_machine_words(&row)?
            );
            return Output::new(store.activation_read(&row)?, text);
        }
        ActivationCommand::Stop { id } => {
            let row = store.stop_activation(*id)?;
            // Where it was started, whatever its thread's placement says now.
            let host = match store.role_route(*id)? {
                Some(route) => Some(route.placement.host),
                None => store.placed(*id)?.map(|placed| placed.host),
            };
            let Some(host) = host else {
                return Output::new(
                    store.activation_read(&row)?,
                    format!("A-{id} stopped; it had no machine yet"),
                );
            };
            let host = shown_host(&host);
            let text = match row.state {
                crate::store::ActivationState::Ended => format!("A-{id} stopped, on {host}"),
                _ => format!("A-{id}: stop pending on {host}, until yardd confirms its job ended"),
            };
            return Output::new(store.activation_read(&row)?, text);
        }
    };
    if !config.role_names().contains(&role.as_str()) {
        return Err(CliError::Usage(format!(
            "{role} is not a role in the config"
        )));
    }
    let settings = config.role(role);
    let charter_path = settings.charter.as_ref().ok_or_else(|| {
        CliError::Usage(format!(
            "[roles.{role}] names no charter, so it has no brief"
        ))
    })?;
    let read = |path: &Path| {
        std::fs::read_to_string(path)
            .map_err(|error| CliError::Usage(format!("{}: {error}", path.display())))
    };
    let charter = read(charter_path)?;
    let authority = config.authority.read().map_err(CliError::Usage)?;
    let subject = crate::store::Subject::parse(subject)?;
    if subject.kind.own_brief() {
        let charter = config
            .single_frame_charter(role, &charter)
            .map_err(CliError::Usage)?;
        let owned = crate::brief::role_names(store, config)?;
        let names: Vec<(&str, &str)> = owned
            .iter()
            .map(|(id, name)| (id.as_str(), name.as_str()))
            .collect();
        let mut brief = if subject.kind == crate::store::SubjectKind::Status {
            crate::status_note::build(
                store,
                &config.jobs.briefs,
                &settings,
                subject.id.unwrap_or_default(),
                &names,
                &authority,
                &charter,
            )
        } else {
            let preamble = crate::briefs::with_role_names(
                &config.jobs.briefs,
                &names,
                &crate::briefs::improve_preamble(&config.jobs.briefs).map_err(CliError::Usage)?,
            )
            .map_err(CliError::Usage)?;
            crate::improve::build(store, role, &settings, &preamble, &authority, &charter)
        }
        .map_err(CliError::Usage)?;
        crate::activations::add_preflight(config, role, subject.kind, false, &mut brief);
        let text = brief.text();
        let value = json!({
            "brief": text,
            "brief_bytes": text.len(),
            "stable_bytes": brief.stable_bytes,
            "lessons_applied": brief.lessons_applied,
            "lessons_left_out": brief.lessons_left_out,
        });
        return Output::raw(value, text);
    }
    let names = crate::brief::role_names(store, config)?;
    let names: Vec<(&str, &str)> = names
        .iter()
        .map(|(id, name)| (id.as_str(), name.as_str()))
        .collect();
    let preamble = crate::briefs::activation_preamble(
        &config.jobs.briefs,
        &names,
        crate::skills::names(config).as_deref(),
    )
    .map_err(CliError::Usage)?;
    let triage = crate::brief::triage_for(store, config, role, subject).map_err(CliError::Usage)?;
    let is_standup = subject.kind == crate::store::SubjectKind::Topic
        && subject
            .id
            .map(|id| store.standup_of_topic(id))
            .transpose()?
            .flatten()
            .is_some();
    let single_charter = if is_standup {
        config
            .single_frame_charter(role, &charter)
            .map_err(CliError::Usage)?
    } else {
        charter.clone()
    };
    let mut brief = crate::brief::build(
        store,
        role,
        &settings,
        subject,
        &preamble,
        &authority,
        &single_charter,
        &triage,
    )
    .map_err(|error| match error {
        crate::brief::BriefError::Store(error) => CliError::from(error),
        other => CliError::Usage(other.to_string()),
    })?;
    let mut standup_brief = false;
    // A stand-up's topic ends on the stand-up's text and ask (roles.md
    // section 4), as its activation's brief does.
    if subject.kind == crate::store::SubjectKind::Topic
        && let Some(id) = subject.id
        && let Some(standup) = store.standup_of_topic(id)?
    {
        standup_brief = true;
        let text = read(&config.jobs.briefs.join(crate::standup::BRIEF_FILE))?;
        let chair = role == store.standup_chair();
        let ask = read(&config.jobs.briefs.join(crate::standup::ask_file(chair)))?;
        let part = crate::standup::part(&text, &ask, standup, id).map_err(CliError::Usage)?;
        crate::standup::into_brief(&mut brief, part);
    }
    if !standup_brief {
        crate::activations::shared_layout(config, role, &charter, &mut brief)
            .map_err(CliError::Usage)?;
    }
    crate::activations::add_preflight(config, role, subject.kind, is_standup, &mut brief);
    // The owner's posts as a session is given them, after yard's text.
    let brief = crate::brief::with_thread_skills(store, subject, brief)
        .map_err(|error| CliError::Usage(error.to_string()))?;
    let mut text = brief.owners.close(brief.text());
    for message in brief.owners.texts() {
        text += &format!("\n{message}\n");
    }
    let value = json!({
        "brief": text,
        "brief_bytes": text.len(),
        "stable_bytes": brief.stable_bytes,
        "lessons_applied": brief.lessons_applied,
        "lessons_left_out": brief.lessons_left_out,
    });
    Output::raw(value, text)
}

#[cfg(test)]
mod call1_tests {
    use super::call1_line;

    #[test]
    fn reports_the_window_average_and_number_counted() {
        assert_eq!(
            call1_line("coordinator", 24, Some(123.5), 2),
            "coordinator fresh activations, last 24h: call-1 cache write average 123.5 tokens (2 counted)"
        );
        assert_eq!(
            call1_line("design", 4, None, 0),
            "design fresh activations, last 4h: call-1 cache write average - tokens (0 counted)"
        );
    }
}
