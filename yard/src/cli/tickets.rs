//! The `yard ticket` and `yard commitment` commands: create, show, mark, hold,
//! set and list tickets, their waits and holds, `ready`, `flake list`, and the
//! lines they print.
//!
//! Edit it for: A change to what a ticket command does or prints.

use crate::ports::github::redact::RedactorConfig;

use super::*;

mod external;
use crate::store::Job;
pub(crate) use external::hold_external;

fn capture_ticket_body(
    store: &Store,
    ticket: TicketId,
    body: &str,
    parent: &Ticket,
) -> Result<String, CliError> {
    Ok(capture_body(body, parent, &store.facts(ticket)?.ruled_out))
}

pub(super) fn commitment_command(
    command: &CommitmentCommand,
    store: &Store,
    config: &Config,
) -> Result<Output, CliError> {
    let commitment = match command {
        CommitmentCommand::Add {
            role,
            when,
            query,
            then,
            repeat,
            even_if_closed,
            on_time,
            ticket,
            no_event,
            normal_model,
        } => {
            let role_config = config.role(role);
            let cap = role_config.commitments_cap;
            let count = when.starts_with("count:");
            if count != query.is_some() {
                return Err(CliError::Usage(
                    "--when count:<n> and --query are given together or not at all".to_string(),
                ));
            }
            if count && (*on_time || *even_if_closed || ticket.is_some() || no_event.is_some()) {
                return Err(CliError::Usage(
                    "count:<n> takes no --no-event, --on-time, --even-if-closed or --ticket"
                        .to_string(),
                ));
            }
            if *on_time {
                store.check_on_time(when)?;
            }
            store.check_no_event(when, *repeat, no_event.as_deref())?;
            let add = || match repeat {
                _ if let Some(query) = query => store.add_count_commitment(
                    role,
                    when,
                    query,
                    then,
                    cap,
                    *repeat,
                    role_config.max_tokens_per_day,
                ),
                true => store.add_repeating_commitment(
                    role,
                    when,
                    then,
                    cap,
                    role_config.max_tokens_per_day,
                ),
                false if *on_time => {
                    store.add_commitment_on_time(role, when, then, cap, *even_if_closed)
                }
                false if *even_if_closed => {
                    store.add_commitment_even_if_closed(role, when, then, cap)
                }
                false => store.add_commitment(role, when, then, cap),
            };
            let about = || match ticket {
                Some(ticket) => store.add_commitment_about(*ticket, when, add),
                None => add(),
            };
            let standing = || match no_event {
                Some(no_event) => store.add_commitment_standing_in(no_event, about),
                None => about(),
            };
            match normal_model {
                true => store.add_commitment_on_normal_model(standing)?,
                false => standing()?,
            }
        }
        CommitmentCommand::Mark { id, clear, .. } => store.mark_commitment(*id, !*clear)?,
        CommitmentCommand::List { role, state } => {
            let states: &[CommitmentState] = match state.as_deref() {
                Some("open") => &[CommitmentState::Open],
                Some("fired") => &[CommitmentState::Fired],
                Some("all") => &[
                    CommitmentState::Open,
                    CommitmentState::Fired,
                    CommitmentState::Done,
                    CommitmentState::Dropped,
                    CommitmentState::Met,
                ],
                None => &[CommitmentState::Open, CommitmentState::Fired],
                Some(other) => {
                    return Err(CliError::Usage(format!(
                        "--state is open, fired or all, not {other}"
                    )));
                }
            };
            let list = store.commitments(role.as_deref(), states)?;
            let text = list
                .iter()
                .map(commitment_line)
                .collect::<Vec<_>>()
                .join("\n");
            return Output::new(list, text);
        }
        CommitmentCommand::Done { id, text } => {
            let before = store.commitment(*id)?;
            if before.closed_by_read() {
                let text = format!(
                    "{} was closed already: its role read the helper job",
                    before.name()
                );
                return Output::new(before, text);
            }
            store.close_commitment(*id, CommitmentState::Done, text.as_deref())?
        }
        CommitmentCommand::Drop { id, why } => {
            store.close_commitment(*id, CommitmentState::Dropped, Some(why))?
        }
    };
    let mut text = commitment_line(&commitment);
    if matches!(command, CommitmentCommand::Add { .. })
        && commitment.repeat
        && let (Some(count), Some(n)) =
            (commitment.count, commitment.trigger.strip_prefix("count:"))
        && n.parse().is_ok_and(|n: i64| count >= n)
    {
        text += &format!("\nalready at {n} or more: it waits for the number to fall first");
    }
    Output::new(commitment, text)
}

/// One commitment: `C-<id>`, role, state, trigger and the text escaped,
/// tab-separated. A repeating one's state reads `open, repeats, fired <n>`.
/// A `count:` one adds its last number, when it was read, and its query.
pub(super) fn commitment_line(commitment: &Commitment) -> String {
    let mut state = word(&commitment.state).unwrap_or_default();
    if commitment.repeat {
        state = format!("{state}, repeats, fired {}", commitment.fires);
    }
    if commitment.normal_model {
        state = format!("{state}, normal model");
    }
    let mut line = format!(
        "{}\t{}\t{}\t{}\t{}",
        commitment.name(),
        commitment.role,
        state,
        crate::store::shown_trigger(&commitment.trigger),
        escape(&commitment.text)
    );
    if let (Some(query), Some(count), Some(at)) = (
        &commitment.query,
        commitment.count,
        commitment.count_read_at,
    ) {
        line += &format!(
            "\tnumber {count} at {}\tquery: {}",
            crate::store::shown_at(at),
            escape(query)
        );
    }
    line
}

/// The warnings on a body just written to `ticket`; none for one filed from
/// a failure, which opens with the failure itself.
fn opening_warnings(ticket: &Ticket, body: &str) -> Vec<String> {
    match ticket.filed_by == crate::store::YARDD {
        true => Vec::new(),
        false => crate::ticket_body::warnings(&ticket.id.to_string(), body),
    }
}

/// A title `yard ticket create` or `yard ticket edit --title` takes: at most
/// 80 characters (descriptions.md, section 6). `yard
/// import` does not ask: an issue's title is GitHub's.
pub(super) fn title_fits(title: &str) -> Result<(), CliError> {
    let max = crate::config::DEFAULT_TITLE_MAX;
    let length = title.chars().count();
    match length > max {
        true => Err(CliError::Usage(format!(
            "the title is {length} characters, over the limit of {max}"
        ))),
        false => Ok(()),
    }
}

/// What `yard ticket new` prints for a filed ticket: its value and its line.
/// In a repo with milestones a ticket with none sorts after every ranked
/// one, so the line says so and how to set one, and the value carries
/// `milestone_missing` (order.md, section 3). A repo with none prints no such line.
pub(crate) fn filed_output(store: &Store, ticket: &Ticket) -> Result<(Value, String), CliError> {
    let mut text = ticket_line(ticket);
    let mut value = serde_json::to_value(ticket)?;
    let ranked = !store.milestone_names(&ticket.repo)?.is_empty();
    if ticket.milestone.as_deref().is_none_or(str::is_empty) && ranked {
        text += &format!(
            "\n{} has no milestone: it sorts after every ranked ticket; set one with `yard ticket milestone {} <name>`",
            ticket.id, ticket.id
        );
        value["milestone_missing"] = json!(true);
    }
    Ok((value, text))
}

pub(super) fn ticket_command(
    command: &TicketCommand,
    store: &Store,
    config: &Config,
    stdin: &mut dyn Read,
    guard: Guard<'_>,
) -> Result<Output, CliError> {
    let read_body = |file: Option<&std::path::Path>, stdin: &mut dyn Read| match file {
        None => Ok(None),
        Some(path) if path.as_os_str() == "-" => {
            let mut body = String::new();
            stdin.read_to_string(&mut body).map_err(CliError::Body)?;
            Ok(Some(body))
        }
        Some(path) => std::fs::read_to_string(path)
            .map(Some)
            .map_err(CliError::Body),
    };
    match command {
        TicketCommand::New(new) => {
            // A ticket for a repo the config does not name could never run.
            if !config.repos.contains_key(&new.repo) {
                let names: Vec<&str> = config.repos.keys().map(String::as_str).collect();
                return Err(CliError::NewTicketRepo(new.repo.clone(), names.join(", ")));
            }
            if config
                .repos
                .get(&new.repo)
                .is_some_and(|repo| repo.access_only)
            {
                return Err(CliError::Usage(format!("{} is access_only", new.repo)));
            }
            // The host mark's refusals read the workers yardd hears
            // (identities.md section 3): yardd files it and sets the mark.
            if new.host.is_some() {
                return Err(CliError::NeedsService("ticket new --host"));
            }
            no_blank_label(&new.labels)?;
            title_fits(&new.title)?;
            if let Some(reason) = crate::store::bad_summary(&new.summary) {
                return Err(CliError::Usage(reason));
            }
            // The repo's milestones, read before anything is written: a name
            // it does not have files nothing (order.md, section 3).
            let milestones = store.milestone_names(&new.repo)?;
            if let Some(name) = &new.milestone
                && !milestones.contains(name)
            {
                let unfinished: Vec<String> = store
                    .milestone_list(Some(&new.repo))?
                    .into_iter()
                    .filter(|row| !row.finished())
                    .map(|row| row.name)
                    .collect();
                let listed = match unfinished.is_empty() {
                    true => "none".to_string(),
                    false => unfinished.join(", "),
                };
                return Err(CliError::Usage(format!(
                    "{name} is no milestone of {}; its unfinished milestones: {listed}",
                    new.repo
                )));
            }
            let body = read_body(new.body_file.as_deref(), stdin)?.unwrap_or_default();
            let warnings = crate::ticket_body::warnings("ticket", &body);
            if !new.as_is && !warnings.is_empty() {
                return Err(CliError::Usage(format!(
                    "{}\nCorrect the opening text or use --as-is to file it unchanged.",
                    warnings.join("\n")
                )));
            }
            let fields = NewTicket {
                github_issue: new.github_issue.map(IssueNumber),
                repo: new.repo.clone(),
                title: new.title.clone(),
                body,
                kind: new.kind,
                internal: new.internal,
                blocked_by: new.blocked_by.clone(),
                tier: new.tier.unwrap_or_default(),
            };
            let moved = Moved {
                diagnose_first: new.diagnose_first,
                milestone: new.milestone.clone(),
                ..Moved::default()
            };
            let ticket = store.joined(|| {
                let ticket = store.new_ticket_moved_by(new.by.as_deref(), &fields, &moved)?;
                let by = new.by.as_deref().unwrap_or(UNKNOWN_FILER);
                store.file_summary(ticket.id, &new.summary, new.visible)?;
                if let Some(level) = new.priority {
                    store.set_priority(ticket.id, level, by, new.why.as_deref())?;
                }
                if new.fixes_main {
                    store.set_fixes_main(ticket.id, true, by, new.why.as_deref())?;
                }
                for label in &new.labels {
                    store.label(ticket.id, label, false)?;
                }
                store.ticket(ticket.id)
            })?;
            let notes = opening_warnings(&ticket, &fields.body);
            let (value, text) = filed_output(store, &ticket)?;
            Ok(Output {
                notes,
                ..Output::new(value, text)?
            })
        }
        TicketCommand::Show(TicketShowArgs { ticket, short }) => {
            let mut output = show(store, *ticket)?;
            if *short {
                output.text = short_show(store, *ticket)?;
            }
            Ok(output)
        }
        TicketCommand::Template(TicketTemplateArgs { repo }) => {
            if let Some(repo) = repo
                .as_ref()
                .filter(|repo| !config.repos.contains_key(*repo))
            {
                let names: Vec<&str> = config.repos.keys().map(String::as_str).collect();
                return Err(CliError::NewTicketRepo(repo.clone(), names.join(", ")));
            }
            let text = config.templates.ticket(repo.as_deref()).to_string();
            Output::new(
                serde_json::json!({ "template": text }),
                text.trim_end().to_string(),
            )
        }
        TicketCommand::List(TicketListArgs { label, milestone }) => {
            tickets(store.list_tickets_where(label, milestone.as_deref())?)
        }
        TicketCommand::Label(TicketLabelArgs {
            ticket,
            label,
            remove,
        }) => {
            if label.trim().is_empty() {
                return Err(CliError::Usage("the label is blank".to_string()));
            }
            store.label(*ticket, label, *remove)?;
            show(store, *ticket)
        }
        TicketCommand::Milestone(TicketMilestoneArgs {
            ticket, milestone, ..
        }) => {
            store.set_milestone(*ticket, milestone.as_deref())?;
            show(store, *ticket)
        }
        TicketCommand::Hold(HoldArgs {
            ticket,
            clear,
            merge_only: true,
            why,
            by,
            until,
            ..
        }) => {
            let by = named(by)?;
            let Some(until) = until else {
                return merge_hold(store, *ticket, *clear, why.as_deref(), by);
            };
            if *clear {
                return Err(CliError::Usage(
                    "--clear takes no --until: it removes the hold and its trigger".to_string(),
                ));
            }
            let hosts: Vec<String> = config.hosts.keys().cloned().collect();
            let why = why.as_deref();
            store.set_merge_hold_until(*ticket, by, why, until, &hosts)?;
            merge_held_output(store, *ticket, by)
        }
        TicketCommand::Hold(HoldArgs {
            clear: false,
            external,
            ..
        }) if !external.is_empty() => Err(CliError::Service(
            "--external reads GitHub: run it through yardd or with --direct".to_string(),
        )),
        TicketCommand::Hold(HoldArgs {
            ticket,
            until,
            sighting,
            issue,
            external,
            clear,
            why,
            ..
        }) => {
            let until = until.as_deref();
            let why = why.as_deref();
            hold(
                store, config, *ticket, until, *sighting, issue, external, *clear, why,
            )?;
            let output = show(store, *ticket)?;
            Ok(held_until_reply(
                store,
                *ticket,
                until.filter(|_| !*clear),
                output,
            ))
        }
        TicketCommand::Capture(TicketCaptureArgs {
            ticket,
            title,
            summary,
            visible,
            body_file,
            by,
        }) => {
            let by = named(by)?;
            if title.trim().is_empty() {
                return Err(CliError::Usage("the title is blank".to_string()));
            }
            if let Some(reason) = crate::store::bad_summary(summary) {
                return Err(CliError::Usage(reason));
            }
            let body = read_body(body_file.as_deref(), stdin)?.unwrap_or_default();
            if body.trim().is_empty() {
                return Err(CliError::Usage("the body is blank".to_string()));
            }
            let parent = store.ticket(*ticket)?;
            let fields = NewTicket {
                github_issue: None,
                repo: parent.repo.clone(),
                title: title.trim().to_string(),
                body: capture_ticket_body(store, *ticket, &body, &parent)?,
                kind: TicketKind::Task,
                internal: true,
                blocked_by: Vec::new(),
                tier: Tier::Normal,
            };
            let check = || {
                guard()?;
                let rows: Vec<_> = store
                    .kept_stop(*ticket)
                    .map_err(|error| error.to_string())?
                    .into_iter()
                    .map(|stop| stop.row)
                    .collect();
                cause_not_found_parked(*ticket, &rows)
            };
            let warning = sighting_unavailable(&parent, config);
            let (capture, rows) =
                store.capture(*ticket, &fields, by, (summary, *visible), check)?;
            let mut text = format!(
                "{} filed to capture evidence for {ticket}; {ticket} holds until the next \
                 sighting, then diagnoses again; {}",
                capture.id,
                rows.iter().map(event_line).collect::<Vec<_>>().join("; ")
            );
            if let Some(reason) = warning {
                text += &format!("; warning: the sighting hold cannot end by itself: {reason}");
            }
            Output::new(capture, text)
        }
        TicketCommand::Place(TicketPlaceArgs {
            ticket,
            node,
            decision,
            by,
        }) => {
            let by = named(by)?;
            let read = store.ticket(*ticket)?;
            if read.state == crate::store::TicketState::Closed {
                return Err(CliError::Usage(format!("{ticket} is closed")));
            }
            let pipeline = config.shape(&read).pipeline;
            if pipeline.node(node).is_none() {
                let nodes: Vec<&str> = pipeline.nodes.iter().map(|n| n.name.as_str()).collect();
                return Err(CliError::Usage(format!(
                    "pipeline {} has no node {node}; its nodes: {}",
                    pipeline.name,
                    nodes.join(", ")
                )));
            }
            // A post's `P-` id is no decision's: a decision post on the
            // ticket printed its `D-` id beside it (t-1231).
            if decision.starts_with("P-") {
                return Err(CliError::Usage(format!(
                    "{decision} is a post, and place takes a decision's id, \
                     D-{n}-<n>: a decision post on {ticket} (`yard post --kind decision \
                     --ticket {ticket}`) prints its D- id beside its post id",
                    n = ticket.0
                )));
            }
            let named_decision = store.decision_named(decision)?;
            if named_decision.ticket != Some(*ticket) {
                return Err(CliError::Usage(format!(
                    "{decision} is not a decision on {ticket}: record one there first"
                )));
            }
            let name = named_decision.name();
            let ends_checks = pipeline.writes_code(node);
            let rows = store.place_ticket_ending_checks_kept(
                *ticket,
                node,
                by,
                &name,
                ends_checks,
                || {
                    guard()?;
                    let facts = store.facts(*ticket).map_err(|error| error.to_string())?;
                    match pipeline.placement_refused(*ticket, node, &facts) {
                        Some(reason) => Err(reason),
                        None => Ok(()),
                    }
                },
            )?;
            let text = format!(
                "{ticket} placed at {node} of pipeline {} under {name}; {}",
                pipeline.name,
                rows.iter().map(event_line).collect::<Vec<_>>().join("; ")
            );
            Output::new(
                json!({"ticket": ticket, "node": node, "decision": name}),
                text,
            )
        }
        TicketCommand::Ready => ready_direct(store, config),
        TicketCommand::Return(_) => Err(CliError::NeedsService("ticket return")),
        TicketCommand::Close(TicketCloseArgs {
            ticket,
            note,
            into,
            split,
            by,
        }) => {
            if let Some(split) = split {
                guard().map_err(CliError::Service)?;
                let slices: serde_json::Value = serde_json::from_str(split)
                    .map_err(|error| CliError::Usage(format!("--split is not JSON: {error}")))?;
                let filed = store.split_by_hand(*ticket, named(by)?, &slices)?;
                let names: Vec<String> = filed.iter().map(ToString::to_string).collect();
                let text = format!("{ticket} split into {}", names.join(", "));
                let written = slices.as_array().into_iter().flatten();
                let notes = filed
                    .iter()
                    .zip(written)
                    .flat_map(|(id, slice)| {
                        let body = slice["body"].as_str().unwrap_or_default();
                        crate::ticket_body::warnings(&id.to_string(), body)
                    })
                    .collect();
                return Ok(Output {
                    notes,
                    ..Output::new(json!({"ticket": ticket, "slices": filed}), text)?
                });
            }
            let event = Event::CloseRequested {
                reason: note.clone(),
                by: named(by)?.to_string(),
            };
            let (name, payload) = event.to_row()?;
            // With nothing on a host or GitHub to save or close, the close is
            // done here; otherwise yardd's next pass does it, lane or no lane
            // (D-830-1).
            match store.close_or_request(*ticket, *into, &name, &payload, guard)? {
                crate::store::CloseDone::Closed { row, .. } => {
                    Output::new(row, format!("{ticket} closed"))
                }
                crate::store::CloseDone::Requested(row) => {
                    let repo = store.ticket(*ticket)?.repo;
                    let text = match config.repos.contains_key(&repo) {
                        true => format!("{ticket} close requested; yardd's next pass closes it"),
                        // No pass runs over a repo the config no longer names
                        // (t-1776): yardd closes it with no git or GitHub call.
                        false => format!(
                            "{ticket} close requested; its repo {repo} is not in the config, \
                             so yardd closes it with no git or GitHub call and leaves its \
                             worktree, branch, PR and issue as they are"
                        ),
                    };
                    Output::new(row, text)
                }
            }
        }
        TicketCommand::Reopen(TicketReopenArgs { ticket, by }) => {
            let by = named(by)?;
            store.reopen_by_hand(*ticket, by)?;
            let text = format!("{ticket} reopened by {by}");
            Output::new(json!({"ticket": ticket}), text)
        }
        TicketCommand::Tier(TicketTierArgs { ticket, tier, by }) => {
            let by = named(by)?;
            let row = store.set_tier(*ticket, *tier, by)?;
            let text = format!("{ticket} tier set to {tier} by {by}");
            Output::new(row, text)
        }
        TicketCommand::Edit(EditArgs {
            ticket,
            at,
            title,
            body_file,
            summary,
            visible,
            running,
            labels,
            by,
        }) => {
            no_blank_label(labels)?;
            if let Some(title) = title {
                title_fits(title)?;
            }
            if let Some(reason) = summary.as_deref().and_then(crate::store::bad_summary) {
                return Err(CliError::Usage(reason));
            }
            let marked = summary.is_some() || visible.is_some();
            let mark = || match marked {
                true => store
                    .set_summary(*ticket, summary.as_deref(), *visible, named(by)?)
                    .map(|_| ())
                    .map_err(CliError::from),
                false => Ok(()),
            };
            let body = read_body(body_file.as_deref(), stdin)?;
            if title.is_none() && body.is_none() {
                // Labels or summary alone do not change the revision.
                return store.atomically(|| {
                    for label in labels {
                        store.label(*ticket, label, false)?;
                    }
                    mark()?;
                    show(store, *ticket)
                });
            }
            let (edited, row) = store.edit_ticket(
                *ticket,
                &TicketEdit {
                    at: *at,
                    title: title.as_deref(),
                    body: body.as_deref(),
                    by: named(by)?,
                    running: *running,
                },
            )?;
            for label in labels {
                store.label(*ticket, label, false)?;
            }
            mark()?;
            let mut text = format!(
                "{ticket} edited by {}: now at revision {}",
                named(by)?,
                edited.revision
            );
            if row.payload["questions_rerun"] == true {
                text.push_str("; the questions step will read the new text");
            }
            let notes = body
                .as_deref()
                .map(|body| opening_warnings(&edited, body))
                .unwrap_or_default();
            Ok(Output {
                notes,
                ..Output::new(row, text)?
            })
        }
        TicketCommand::Priority(TicketPriorityArgs {
            ticket,
            level,
            why,
            by,
        }) => {
            let by = named(by)?;
            let row = store.set_priority(*ticket, *level, by, why.as_deref())?;
            let text = format!("{ticket} priority set to {level} by {by}");
            Output::new(row, text)
        }
        TicketCommand::FixesMain(TicketFixesMainArgs {
            ticket,
            clear,
            why,
            by,
        }) => {
            let by = named(by)?;
            let row = store.set_fixes_main(*ticket, !*clear, by, why.as_deref())?;
            let text = match clear {
                true => format!("{ticket} is no longer marked as fixing main, by {by}"),
                false => format!("{ticket} marked as fixing main by {by}"),
            };
            Output::new(row, text)
        }
        // Whether the host lists the repo and takes outside text is known
        // to yardd only.
        TicketCommand::Mark(MarkArgs { .. }) => Err(CliError::NeedsService("ticket mark")),
        TicketCommand::Block(TicketBlockArgs { ticket, by }) => {
            store.block(*ticket, *by)?;
            show(store, *ticket)
        }
        TicketCommand::Unblock(TicketUnblockArgs { ticket, by }) => {
            store.unblock(*ticket, *by)?;
            show(store, *ticket)
        }
    }
}

pub(super) fn run_pass(
    ticket: TicketId,
    host: Option<&str>,
    holder: Option<&str>,
    env: &Env<'_>,
) -> Result<Output, CliError> {
    let row = env.store.ticket(ticket)?;
    let repo = row.repo.clone();
    if !env.config.repos.contains_key(&repo) {
        return Err(CliError::UnknownRepo(repo));
    }
    let hosts = &env.config.hosts;
    let host = match (host, hosts.keys().next()) {
        (Some(host), _) => host,
        (None, Some(only)) if hosts.len() == 1 => only.as_str(),
        (None, _) => {
            let names: Vec<&str> = hosts.keys().map(String::as_str).collect();
            return Err(CliError::NoHost(names.join(", ")));
        }
    };
    if !hosts.contains_key(host) {
        return Err(CliError::UnknownHost(host.to_string()));
    }
    // A ticket roles work by hand runs no pass (parks.md, "Tickets no lane
    // works").
    if let Some(bar) = crate::store::run_bar(&row) {
        return Err(CliError::Service(format!("{ticket} not run: {bar}")));
    }
    // The host marks (identities.md section 3). This path hears no worker,
    // so a host that runs through one is taken to take only marked tickets,
    // as the store takes it for a claim; yardd knows, and `yard run` there
    // asks it.
    let remote = env.config.remote(host);
    if let Some(bar) = crate::store::mark_bar(&row, host, remote, false) {
        let by_worker = match remote && row.host_mark.is_none() {
            true => " (--direct cannot hear the worker's only_marked: ask yardd)",
            false => "",
        };
        return Err(CliError::Service(format!(
            "{ticket} not run: {bar}{by_worker}"
        )));
    }
    // The steps whose result only `yardd` can take: the pass stops before
    // starting one, so it says which at its start (D-474-1).
    let unread: Vec<&str> = [
        (JobKind::Diagnose, "diagnose"),
        (JobKind::Plan, "plan"),
        (JobKind::PlanVerify, "plan verify"),
        (JobKind::Review, "review"),
        (JobKind::Behaviour, "behaviour review"),
        (JobKind::Verify, "verify"),
    ]
    .into_iter()
    .filter(|(kind, _)| !env.jobs.reads_result(*kind))
    .map(|(_, name)| name)
    .collect();
    if !unread.is_empty() {
        eprintln!(
            "yard: this run starts no {} job: their results need yardd, so it stops at the first",
            unread.join(", ")
        );
    }
    let store = env.store;
    let issued = move |word: &str| {
        !matches!(
            store.token_by_hash(&crate::service::actor::hash(word)),
            Ok(None)
        )
    };
    let redactor = Redactor::from_config(env.config, Box::new(issued));
    let github = Redacting {
        code_host: env.code_host,
        redactor: &redactor,
        failed: &|| store.remover_failed(),
    };
    // This path hears no worker: the hosts a diagnosis may name are read
    // from the config alone.
    let hosts = || crate::conductor::HostFacts {
        marks: crate::dispatcher::mark_refusals(env.config, None, &row),
        kinds: crate::dispatcher::host_kinds(env.config, None),
        only_marked: Default::default(),
    };
    let conductor = Conductor {
        told_main_red: Default::default(),
        fresh: None,
        hosts: Some(&hosts),
        others: None,
        store: env.store,
        code_host: &github,
        jobs: env.jobs,
        git: env.git,
        holder: holder.map_or_else(|| crate::service::holder(host), str::to_string),
        host: host.to_string(),
        passes: env.config.jobs.state.join("passes"),
        repo,
        config: crate::conductor::settings::in_force(env.config, env.store)?,
        retake: None,
    };
    outcome(&conductor.run(ticket)?)
}

pub(crate) fn outcome(report: &Report) -> Result<Output, CliError> {
    let (mut value, text, code) = match &report.outcome {
        Outcome::Done => (json!({"outcome": "done"}), "done".to_string(), EXIT_DONE),
        Outcome::Wait { step, on } => {
            let on = waiting_on(on);
            let value = json!({"outcome": "wait", "step": step, "on": on});
            (value, format!("wait at {step}: {on}"), EXIT_WAIT)
        }
        Outcome::Park(park) => {
            let reason = word(&park.reason)?;
            let mut text = format!("park at {}: {reason}\n{}", park.step, park.seen);
            if !park.logs.is_empty() {
                text += &format!("\nlogs: {}", park.logs.join(", "));
            }
            (json!({"outcome": "park", "report": park}), text, EXIT_PARK)
        }
    };
    value["alerts"] = json!(report.alerts);
    let alerts = report
        .alerts
        .iter()
        .map(|round| format!("alert: round {round}\n"));
    Ok(Output {
        value,
        text: alerts.collect::<String>() + &text,
        code,
        raw: false,
        notes: Vec::new(),
    })
}

pub(super) fn waiting_on(wait: &Wait) -> String {
    match wait {
        Wait::Pr(PrWait::StaleHead { seen, pushed }) => {
            format!("GitHub shows head {seen}, not the pushed {pushed}")
        }
        Wait::Pr(PrWait::NoChecks { .. }) => "the PR has no checks yet".to_string(),
        Wait::PrNotRead => "the PR was not read".to_string(),
        Wait::MergeRefused(message) => format!("GitHub refused the merge: {message}"),
        Wait::MergeHeld(held) => format!("a merge hold, {held}"),
        Wait::SecondReview(why) => format!("a second review, {why}"),
        Wait::HostCheck {
            check,
            host,
            detail,
        } => format!(
            "the host check {check} on {host}: {detail}",
            host = crate::config::shown_host(host)
        ),
        Wait::Blockers(why) => format!("open blockers: {why}"),
        Wait::Overlap(why) => format!("an overlapping ticket ahead: {why}"),
        Wait::ChecksPending => "checks are still running".to_string(),
        Wait::RateLimited(wait) => format!("GitHub's rate limit, for {}s", wait.as_secs()),
        Wait::Held(_, crate::ports::HeldBy::MergeLock { repo, holder }) => {
            format!("{holder} holds {repo}'s merge lock: one merge at a time")
        }
        Wait::Held(wait, _) => format!("yardd held the call, for {}s", wait.as_secs()),
        Wait::HostDown(host) => format!(
            "the worker for {host} is not connected",
            host = crate::config::shown_host(host)
        ),
        Wait::BuildSlot(host) => format!(
            "a free build slot on {host}",
            host = crate::config::shown_host(host)
        ),
        Wait::NoTools(host) => {
            format!(
                "no tools version is installed on {host} yet: run `yard tools deploy <sha>`",
                host = crate::config::shown_host(host)
            )
        }
        Wait::Lane => "its merge wait ended: it waits for a free lane".to_string(),
        Wait::Moving => "its host's own work waits: it is to move".to_string(),
        Wait::PassRunning => "another pass over the ticket is running on this host".to_string(),
        Wait::CiHistoryRead => {
            "the CI failure's git history could not be read; retrying".to_string()
        }
        Wait::Rerun => "CI was asked to rerun the failed jobs".to_string(),
        Wait::FailedRunNotDone => "a failed run still has jobs running".to_string(),
        Wait::NoModel(why) => why.clone(),
        Wait::Quota(kind, out) => format!(
            "no entry of the {kind} list may run on quota: {}",
            out.join(", ")
        ),
        Wait::DispatchStopped(kind, whys) => format!(
            "no entry of the {kind} list may run on this host: {}",
            whys.join(", ")
        ),
        Wait::StaleConflict => {
            "GitHub still reports a conflict with main that is already merged".to_string()
        }
        Wait::MainRed(failed) => format!("main is red, and what fails is main's: {failed}"),
        Wait::Marked(host) => format!(
            "the diagnosis found the bug only on {shown}'s platform: marked host:{host}, \
             and it builds there",
            shown = crate::config::shown_host(host)
        ),
        Wait::Fenced => "review trust was turned on during the pass: the next pass reads \
                         the record again"
            .to_string(),
    }
}

/// The refusal of an `--until` that is no day: a ticket's close is a wait on
/// another ticket, which `yard ticket block` makes, not a start hold.
fn not_a_day(ticket: TicketId, until: &str) -> String {
    let closes = until
        .strip_prefix("ticket:")
        .and_then(|rest| rest.strip_suffix(":closed"))
        .and_then(|on| on.parse::<i64>().ok());
    match closes {
        Some(on) => format!(
            "--until {until} is no start hold: a start hold waits on a day, --sighting or \
             --issue. To make {ticket} wait for {}, run `yard ticket block {ticket} --by {}`",
            TicketId(on),
            TicketId(on)
        ),
        None => format!("\"{until}\" is not a day: write YYYY-MM-DD, for example 2027-01-07"),
    }
}

/// Why an issue comment cannot end a ticket's sighting hold.
fn sighting_unavailable(ticket: &Ticket, config: &Config) -> Option<String> {
    if ticket.internal {
        return Some(format!(
            "{} is internal and has no issue for sightings",
            ticket.id
        ));
    }
    if ticket.github_issue.is_none() {
        return Some(format!("{} has no GitHub issue for sightings", ticket.id));
    }
    if config
        .repos
        .get(&ticket.repo)
        .is_none_or(|repo| repo.sighting_logins.is_empty())
    {
        return Some(format!("{} has no sighting_logins configured", ticket.repo));
    }
    None
}

/// The holds `yard ticket hold` names, its external ones aside.
fn named_holds(
    store: &Store,
    config: &Config,
    ticket: TicketId,
    until: Option<&str>,
    sighting: bool,
    issues: &[i64],
    clear: bool,
) -> Result<Vec<Hold>, CliError> {
    let usage = |text: &str| Err(CliError::Usage(text.to_string()));
    let mut holds = Vec::new();
    match until {
        None => {}
        Some("") if clear => holds.push(Hold::Date {
            until: Timestamp(0),
        }),
        Some(day) => match store.day_named(day).map(|day| day.start) {
            Some(until) if !clear => holds.push(Hold::Date { until }),
            Some(_) => return usage("--clear --until takes no day"),
            None => return usage(&not_a_day(ticket, day)),
        },
    }
    if sighting {
        if !clear && let Some(reason) = sighting_unavailable(&store.ticket(ticket)?, config) {
            return Err(CliError::Usage(reason));
        }
        holds.push(Hold::Sighting);
    }
    for issue in issues {
        if *issue <= 0 {
            return usage(&format!("#{issue} is not an issue number"));
        }
        holds.push(Hold::Issue {
            issue: IssueNumber(*issue),
        });
    }
    Ok(holds)
}

/// The refusal of a hold on a ticket a job may be running.
fn running(ticket: TicketId, holder: &str) -> CliError {
    CliError::Usage(format!(
        "{ticket} is running (claimed by {holder}): hold it once it stops"
    ))
}

/// `yard ticket hold`: set the named holds, or with `clear` remove them, or
/// every hold when none is named. A hold is set only on a ticket that is
/// not running. Setting an external hold reads GitHub: [`hold_external`].
#[allow(clippy::too_many_arguments)] // the flags `yard ticket hold` takes, each named at its call
pub(super) fn hold(
    store: &Store,
    config: &Config,
    ticket: TicketId,
    until: Option<&str>,
    sighting: bool,
    issues: &[i64],
    external: &[String],
    clear: bool,
    why: Option<&str>,
) -> Result<(), CliError> {
    // Checked before any read or write, so a refused reason writes nothing.
    Store::check_why(ticket, why)?;
    let holds = named_holds(store, config, ticket, until, sighting, issues, clear)?;
    if clear {
        let external = external
            .iter()
            .map(|url| external::parse(url))
            .collect::<Result<Vec<_>, _>>()?;
        // One transaction: the clear and its reason land together or not at
        // all. The holds recorded are the ones the store removed.
        store.atomically(|| -> Result<(), CliError> {
            let mut cleared: Vec<String> = Vec::new();
            if holds.is_empty() && external.is_empty() {
                // Read before the clear removes them.
                cleared.extend(
                    store
                        .external_holds(ticket)?
                        .iter()
                        .map(|hold| format!("--external {}", hold.name)),
                );
                cleared.extend(
                    store
                        .clear_hold(ticket, None)?
                        .iter()
                        .map(|hold| hold_name(store, hold)),
                );
            }
            for hold in &holds {
                cleared.extend(
                    store
                        .clear_hold(ticket, Some(hold))?
                        .iter()
                        .map(|hold| hold_name(store, hold)),
                );
            }
            for hold in &external {
                if store.clear_external_hold(ticket, &hold.repo, hold.number)? {
                    cleared.push(format!("--external {}#{}", hold.repo, hold.number));
                }
            }
            store.note_hold_cleared(ticket, &cleared, why)?;
            Ok(())
        })?;
        return Ok(());
    }
    if holds.is_empty() {
        return Err(CliError::Usage(
            "name a hold: --until <YYYY-MM-DD>, --sighting, --issue <n> or --external <url>; \
             or --clear"
                .to_string(),
        ));
    }
    for hold in &holds {
        match store.hold_why(ticket, hold, why) {
            // Checked by the store in the transaction that inserts the hold.
            Err(StoreError::AlreadyClaimed { holder, .. }) => {
                return Err(running(ticket, &holder));
            }
            other => other?,
        }
    }
    Ok(())
}

/// `yard ticket hold --merge-only`: set the ticket's merge hold, or clear
/// it with `clear` (move.md, section 3). Setting one on a `fixes_main`
/// ticket warns that main stays red until it is cleared.
pub(super) fn merge_hold(
    store: &Store,
    ticket: TicketId,
    clear: bool,
    why: Option<&str>,
    by: &str,
) -> Result<Output, CliError> {
    store.set_merge_hold(ticket, !clear, by, why)?;
    if !clear {
        return merge_held_output(store, ticket, by);
    }
    let mut output = show(store, ticket)?;
    output.text = format!("{ticket}'s merge hold cleared by {by}\n{}", output.text);
    Ok(output)
}

/// What setting a merge hold prints.
fn merge_held_output(store: &Store, ticket: TicketId, by: &str) -> Result<Output, CliError> {
    let mut output = show(store, ticket)?;
    output.text = format!("{ticket}'s merge held by {by}\n{}", output.text);
    if store.ticket(ticket)?.fixes_main {
        output.notes.push(format!(
            "{ticket} is marked as fixing main: while its merge is held, a red main stays red"
        ));
    }
    Ok(output)
}

/// The reply to a hold set on a named day: its date hold ends at that day's
/// midnight, and the reply writes that time out in full, where `show` writes
/// only the date. `until` is the day as typed, when a date hold was set.
pub(super) fn held_until_reply(
    store: &Store,
    ticket: TicketId,
    until: Option<&str>,
    mut output: Output,
) -> Output {
    if let Some(day) = until.and_then(|day| store.day_named(day)) {
        output.text = format!(
            "{ticket} held until {}\n{}",
            store.full_end(day.start),
            output.text
        );
    }
    output
}

/// A hold as the flag that names it, for the record of a clear: `--until
/// 2027-01-07`, `--sighting`, `--issue 41`.
fn hold_name(store: &Store, hold: &Hold) -> String {
    match hold {
        Hold::Date { until } => format!("--until {}", store.date_of(*until)),
        Hold::Sighting => "--sighting".to_string(),
        Hold::Issue { issue } => format!("--issue {}", issue.0),
    }
}

/// A hold as `yard ticket show` prints it.
pub(super) fn hold_line(store: &Store, hold: &Hold) -> String {
    match hold {
        Hold::Date { until } => format!("until {}", store.hold_end(*until)),
        Hold::Sighting => "until the next sighting on its issue".to_string(),
        Hold::Issue { issue } => format!("until issue #{issue} closes"),
    }
}

/// A compact human view; the JSON value remains the complete ticket.
pub(super) fn short_show(store: &Store, id: TicketId) -> Result<String, CliError> {
    let ticket = store.ticket(id)?;
    let mut lines = vec![
        ticket_line(&ticket),
        format!("revision: {}", ticket.revision),
    ];
    let blockers = store.open_blockers(id)?;
    if !blockers.is_empty() {
        lines.push(format!("blocked by: {}", ids(&blockers)));
    }
    for hold in store.holds(id)? {
        lines.push(format!("held {}", hold_line(store, &hold)));
    }
    for hold in store.external_holds(id)? {
        lines.push(format!("waiting on {}", hold.name));
    }
    if let Some(hold) = store.merge_hold(id)? {
        lines.push(format!("merge held by {}: {}", hold.by, escape(&hold.why)));
    }
    if let Some(wait) = store.shown_wait(id)? {
        let mut line = wait.line();
        if let Some(cause) = &wait.cause {
            line += &format!(", cause {cause}");
        }
        if let Some(detail) = &wait.detail {
            line += &format!(": {}", escape(detail));
        }
        lines.push(line);
    }
    if let Some(park) = store.open_park(id)? {
        lines.push(format!("park taken by: {} (P-{})", park.addressee, park.id));
    }
    if let Some(trigger) = store.pending_until(id)? {
        lines.push(format!(
            "unparks when {}",
            crate::store::shown_trigger(&trigger)
        ));
    }
    let stops = store.newest_named(id, &["parked", "spend.stopped"], i64::MAX)?;
    if let Some(stop) = stops.last() {
        let reason = stop
            .payload
            .get("reason")
            .and_then(Value::as_str)
            .unwrap_or(if stop.name == "spend.stopped" {
                "spend.stopped"
            } else {
                "unknown"
            });
        lines.push(format!(
            "last stop: {reason} ({})",
            crate::store::shown_at(stop.at)
        ));
        if let Some(seen) = stop.payload.get("seen").and_then(Value::as_str) {
            let line = escape(seen);
            let end = line
                .char_indices()
                .nth(200)
                .map_or(line.len(), |(at, _)| at);
            lines.push(format!(
                "  {}{}",
                &line[..end],
                if end < line.len() { "…" } else { "" }
            ));
        }
    }
    let edits = store.newest_named(id, &["ticket.edited", "ticket.body_changed"], i64::MAX)?;
    if let Some(edit) = edits.last() {
        let by = edit
            .payload
            .get("by")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        let revision = edit
            .payload
            .get("revision")
            .and_then(Value::as_i64)
            .map_or(String::new(), |n| format!(", revision {n}"));
        lines.push(format!(
            "last ticket edit: by {by}{revision} ({})",
            crate::store::shown_at(edit.at)
        ));
    }
    let recent_events = store.last_events(id, 3)?;
    let recent: Vec<_> = recent_events.iter().rev().collect();
    if !recent.is_empty() {
        lines.push(format!(
            "recent changes: {}",
            recent
                .iter()
                .map(|event| format!("{} ({})", event.name, crate::store::shown_at(event.at)))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    lines.push(format!("full ticket: yard ticket show {id}"));
    Ok(lines.join("\n"))
}

pub(super) fn show(store: &Store, id: TicketId) -> Result<Output, CliError> {
    let ticket = store.ticket(id)?;
    let blockers = store.open_blockers(id)?;
    let mut text = ticket_line(&ticket);
    if let Some(summary) = &ticket.summary {
        text += &format!("\nsummary: {summary}");
    }
    text += &format!("\nvisible: {}", if ticket.visible { "yes" } else { "no" });
    // The rest of the display is historical evidence, not current facts.
    let events = store.events_named(
        id,
        &[
            crate::store::CHECK_MACHINE_RESERVED,
            crate::store::CHECK_MACHINE_USAGE,
            "job.retried",
            "job.model_picked",
            "close.saved",
            "close.saved_deleted",
        ],
    )?;
    let remote_checks = crate::service::check_machines::lines(
        events
            .iter()
            .map(|event| (event.name.as_str(), &event.payload)),
    );
    let events = events
        .iter()
        .map(Event::from_row)
        .collect::<Result<Vec<_>, _>>()?;
    // Direct reads still work while another build owns the kept version.
    let facts = crate::store::event_read::strict_facts(store, id)?;
    let effective = facts.tier(ticket.tier);
    // Where a close saved the unmerged work, until yardd deletes the ref.
    let mut saved = None;
    // The builds that quit with no edit, and where each moved (models.md
    // section 3).
    let mut gave_up = Vec::new();
    let mut unfinished = Vec::new();
    for event in &events {
        match event {
            Event::JobRetried {
                job,
                rule,
                model,
                text,
                next,
                ..
            } if rule == "gave_up" => gave_up.push((*job, model, text, next)),
            Event::JobRetried {
                job,
                kind,
                rule,
                model,
                text,
                ..
            } if rule == "unfinished" => unfinished.push((*job, *kind, model, text)),
            Event::CloseSaved { reference, commit } => saved = Some((reference, commit)),
            Event::CloseSavedDeleted { .. } => saved = None,
            _ => {}
        }
    }
    text += &format!("\ntier: {}", ticket.tier);
    if effective != ticket.tier {
        text += &format!(", review {effective} (raised by the conductor)");
    }
    text += &format!("\nfiled by: {}", ticket.filed_by);
    text += &format!("\nrevision: {}", ticket.revision);
    let priority = store.effective_priority(id)?;
    text += &format!("\npriority: {}", priority_text(&ticket, &priority));
    if let Some(issue) = ticket.github_issue {
        text += &format!("\nissue: #{issue}");
    }
    if ticket.internal {
        text += "\ninternal";
    }
    if !blockers.is_empty() {
        text += &format!("\nblocked by: {}", ids(&blockers));
    }
    if !ticket.labels.is_empty() {
        text += &format!("\nlabels: {}", ticket.labels.join(", "));
    }
    if let Some(milestone) = &ticket.milestone {
        text += &format!("\nmilestone: {milestone}");
    }
    if let Some(branch) = &ticket.branch {
        text += &format!("\nbranch: {branch}");
    }
    if ticket.rounds_before > 0 {
        text += &format!("\nrounds before yard: {}", ticket.rounds_before);
    }
    if ticket.diagnose_first {
        text += "\ndiagnose first";
    }
    if ticket.outside {
        text += "\noutside: its text came from a login not on the repo's team_logins";
    }
    if let Some(host) = &ticket.host_mark {
        text += &format!("\nmarked: host:{host}");
    }
    if ticket.host_mark.is_none()
        && let Some(why) = store.host_labels(id)?.why
    {
        text += &format!("\nhost label: not marked: {why}");
    }
    if ticket.run_mark {
        text += "\nrun: closed by hand, no lane";
    }
    for harness in &ticket.not_harness {
        text += &format!("\nmarked: not-harness:{harness}");
    }
    let holds = store.holds(id)?;
    for hold in &holds {
        text += &format!("\nheld {}", hold_line(store, hold));
    }
    let external = store.external_holds(id)?;
    for hold in &external {
        text += &format!("\nwaiting on {}", hold.name);
    }
    let merge_hold = store.merge_hold(id)?;
    if let Some(hold) = &merge_hold {
        text += &format!(
            "\nmerge held by {} since {}: {}",
            hold.by,
            crate::store::shown_at(hold.since),
            hold.why
        );
        if let Some((until, never)) = store.merge_hold_until(id)? {
            text += &match never {
                false => format!(
                    "\nmerge hold clears when {}",
                    crate::store::shown_trigger(&until)
                ),
                true => format!(
                    "\nmerge hold stays: {} can no longer fire",
                    crate::store::shown_trigger(&until)
                ),
            };
        }
    }
    // The running members of its group (console-api.md, "Running members"),
    // when no park holds it.
    let place = conductor::place(store.shape(&ticket), &facts, None).position;
    if let conductor::Position::Run(step) = place
        && store.is_claimed(id)?
        && store.open_park(id)?.is_none()
        && let Some(members) =
            conductor::members_at(store.shape(&ticket), &facts, step, &store.started_jobs(id)?)
        && !members.is_empty()
    {
        text += &format!("\nrunning: {members}");
    }
    // Why it waits now (worker.md section 6b).
    let waiting = store.shown_wait(id)?;
    if let Some(waiting) = &waiting {
        text += &format!("\n{}", waiting.line());
        // A merge wait names its cause: a merge hold, a red release run or
        // a second review, and what it waits for.
        if let (Some(cause), "merge") = (&waiting.cause, waiting.reason.as_str()) {
            text += &format!(", cause {cause}");
            if let Some(detail) = &waiting.detail {
                text += &format!(": {detail}");
            }
        }
    }
    // When the ticket's build-slot wait began (worker.md section 6b): it
    // holds across a change of reason, and is none for a parked, held or
    // closed ticket.
    let slot_wait = match store.slot_wait(id)?.and_then(|wait| wait.since_ms) {
        Some(since)
            if holds.is_empty()
                && store.open_park(id)?.is_none()
                && ticket.state != crate::store::TicketState::Closed =>
        {
            Some(since)
        }
        _ => None,
    };
    if let Some(since) = slot_wait {
        text += &format!(
            "\nbuild-slot wait since {}; the reason above can change without losing its place",
            crate::store::shown_at(Timestamp(since))
        );
    }
    let jobs = store.jobs(id)?;
    let spent = Spent::of(&jobs);
    if spent.jobs > 0 {
        text += &format!("\nspent: {}", spent.line());
    }
    for line in remote_checks {
        text += &format!("\n{line}");
    }
    let on_author = on_author_family(&jobs, &events);
    for (job, model, wrote) in &on_author {
        text += &format!(
            "\n{} job {} ran on {model}, a family that wrote the {wrote}",
            job.kind, job.key
        );
    }
    let gave_up = gave_up
        .into_iter()
        .map(|(id, model, said, next)| {
            let key = jobs.iter().find(|job| job.id == id).map(|job| &job.key);
            json!({ "job": key, "model": model, "text": said, "next": next })
        })
        .collect::<Vec<_>>();
    for moved in &gave_up {
        let field = |name: &str| moved[name].as_str();
        text += &format!(
            "\njob.retried gave_up: build job {} on {} gave up, next {}: {}",
            field("job").unwrap_or("unknown"),
            field("model").unwrap_or("unknown"),
            field("next").unwrap_or("not chosen, waiting for quota"),
            field("text").unwrap_or_default(),
        );
    }
    let unfinished = unfinished
        .into_iter()
        .map(|(id, kind, model, said)| {
            let key = jobs.iter().find(|job| job.id == id).map(|job| &job.key);
            json!({"job": key, "kind": kind.to_string(), "model": model, "text": said})
        })
        .collect::<Vec<_>>();
    for retry in &unfinished {
        let field = |name: &str| retry[name].as_str().unwrap_or("unknown");
        text += &format!(
            "\njob.retried unfinished: {} job {} on {} continued: {}",
            field("kind"),
            field("job"),
            field("model"),
            field("text")
        );
    }
    if let Some((reference, commit)) = saved {
        text += &format!("\nsaved work: {reference} at {commit}");
    }
    if !ticket.body.is_empty() {
        text += &format!("\n\n{}", ticket.body);
    }
    let unparks = store.pending_until(id)?;
    if let Some(park) = store.open_park(id)? {
        text += &format!("\n\n{}", post_text(&park));
    }
    if let Some(trigger) = &unparks {
        text += &format!("\nunparks when {}", crate::store::shown_trigger(trigger));
    }
    let note = store.ticket_note(id)?;
    if let Some(note) = &note {
        text += &format!(
            "\n\nNote, from the plan comment by {} ({}); not a decision:\n{}",
            note.author, note.url, note.text
        );
    }
    let mut value = serde_json::to_value(ticket)?;
    value["note"] = serde_json::to_value(&note)?;
    value["unparks"] = json!(unparks);
    value["saved_work"] = match saved {
        Some((reference, commit)) => json!({ "ref": reference, "commit": commit }),
        None => Value::Null,
    };
    value["effective_tier"] = json!(effective);
    value["blocked_by"] = json!(blockers);
    value["holds"] = json!(holds);
    value["external"] = json!(external);
    value["merge_hold"] = json!(merge_hold);
    value["spent"] = json!(spent);
    value["priority_effective"] = json!(priority.level);
    value["priority_from"] = json!(priority.from);
    value["waiting"] = waiting.map_or(Value::Null, |waiting| waiting.json());
    value["slot_wait_since"] = json!(slot_wait);
    // Left out when there is none, so the record reads as it did.
    if !on_author.is_empty() {
        value["author_family_jobs"] = on_author
            .iter()
            .map(|(job, model, wrote)| {
                json!({ "job": job.key, "kind": job.kind.to_string(), "model": model,
                        "wrote": wrote })
            })
            .collect();
    }
    if !unfinished.is_empty() {
        value["unfinished"] = unfinished.into();
    }
    if !gave_up.is_empty() {
        value["gave_up"] = gave_up.into();
    }
    Output::new(value, text)
}

/// The jobs whose latest pick ran on an author's family (`author_family`),
/// oldest first: each with its model and what that family wrote.
fn on_author_family<'a>(
    jobs: &'a [Job],
    events: &'a [Event],
) -> Vec<(&'a Job, &'a str, &'static str)> {
    jobs.iter()
        .filter_map(|job| {
            let (model, on_author) = events.iter().rev().find_map(|event| match event {
                Event::JobModelPicked {
                    job: id,
                    model,
                    author_family,
                    ..
                } if *id == job.id => Some((model.as_str(), *author_family)),
                _ => None,
            })?;
            let wrote = match job.kind {
                JobKind::PlanVerify => "plan",
                _ => "change",
            };
            on_author.then_some((job, model, wrote))
        })
        .collect()
}

/// The days `yard flake list` counts recent sightings over.
pub(super) const FLAKE_DAYS: i64 = 7;

/// `yard flake list`: each test seen flaky, with its flake ticket (marked
/// `closed` when it is), its sightings in the last [`FLAKE_DAYS`] days by
/// host, and its total.
pub(super) fn flake_list(store: &Store) -> Result<Output, CliError> {
    let days = FLAKE_DAYS;
    let since = Timestamp(store.now().0 - days * 24 * 60 * 60 * 1000);
    let lines = store.flake_list(since)?;
    let mut text = format!("flaky tests, last {days} days");
    if lines.is_empty() {
        text += "\nno flakes seen";
    }
    for line in &lines {
        let ticket = match (line.ticket, line.closed) {
            (None, _) => "-".to_string(),
            (Some(ticket), false) => ticket.to_string(),
            (Some(ticket), true) => format!("{ticket} closed"),
        };
        let hosts: Vec<String> = line
            .hosts
            .iter()
            .map(|(host, seen)| format!("{host} {seen}", host = crate::config::shown_host(host)))
            .collect();
        let hosts = match hosts.is_empty() {
            true => "none recent".to_string(),
            false => hosts.join(", "),
        };
        text += &format!("\n{} {ticket}: {hosts}; {} in all", line.test, line.total);
    }
    let value: Vec<Value> = lines
        .iter()
        .map(|line| {
            json!({
                "test": line.test,
                "ticket": line.ticket,
                "closed": line.closed,
                "hosts": line.hosts.iter().map(|(host, seen)| (host.clone(), json!(seen)))
                    .collect::<serde_json::Map<String, Value>>(),
                "recent": line.recent(),
                "total": line.total,
            })
        })
        .collect();
    Output::new(json!({ "days": days, "flakes": value }), text)
}

/// `yard waits`: `held[]` over the last `days` days, as `GET /api/rounds`
/// gives it, with `unseen_secs` and `held_from`, then `blocked[]`, blocked
/// time by the ticket that blocks, with `blocked_from`. A window longer than
/// a record says since when it counts.
pub(super) fn waits(store: &Store, days: u32) -> Result<Output, CliError> {
    if !(1..=90).contains(&days) {
        return Err(CliError::Usage(format!(
            "--days is {days}: it is from 1 to 90"
        )));
    }
    let since = Timestamp(store.now().0 - i64::from(days) * 24 * 60 * 60 * 1000);
    let report = store.held_report(since)?;
    let hours = |secs: i64| format!("{:.1}h", secs as f64 / 3600.0);
    let mut text = format!("where waiting went, last {days} days");
    if report.held_from > since {
        text += &format!(" (since {})", store.date_of(report.held_from));
    }
    if report.held.is_empty() {
        text += "\nno waits recorded";
    }
    for line in &report.held {
        let on = line.host.as_ref().map_or(String::new(), |host| {
            format!(" on {}", crate::config::shown_host(host))
        });
        text += &format!(
            "\n{}{on}: {} over {} tickets, median {}, p90 {}, at most {} at once, {} holding a lane",
            line.reason,
            hours(line.total_secs),
            line.tickets,
            hours(line.median_secs),
            hours(line.p90_secs),
            line.peak_tickets,
            hours(line.lane_secs),
        );
    }
    text += &format!("\nnot recorded: {}", hours(report.unseen_secs));
    let blocked = store.blocked_report(since)?;
    text += &format!("\n\nblocked on a ticket, last {days} days");
    if blocked.blocked_from > since {
        text += &format!(" (since {})", store.date_of(blocked.blocked_from));
    }
    match blocked.blocked.is_empty() {
        true => text += "\nno ticket was blocked by another",
        false => text += "\nticket\tstate\ttickets\ttotal\tOnly blocker (upper bound)\ttitle",
    }
    for line in &blocked.blocked {
        text += &format!(
            "\n{}\t{}\t{}\t{}\t{}\t{}",
            line.ticket,
            line.state,
            line.tickets,
            hours(line.total_secs),
            hours(line.sole_secs),
            line.title,
        );
    }
    let value = json!({
        "days": days,
        "held": report.held,
        "unseen_secs": report.unseen_secs,
        "held_from": report.held_from.0,
        "blocked": blocked.blocked,
        "blocked_from": blocked.blocked_from.0,
    });
    Output::new(value, text)
}

/// `ticket ready` with no service: yardd answers it over its live sets, and
/// here no dispatcher runs, so they are empty (order.md section 3).
fn ready_direct(store: &Store, config: &Config) -> Result<Output, CliError> {
    let none = BTreeSet::new();
    let config = crate::settings::in_force(config, store)?;
    let shares = Shares::count(store, &config, &none, &none)?;
    ready_shared(store, &config, shares, None)
}

/// `yard ticket ready` with a repo's lanes counted in `shares`: the order
/// the dispatcher will use.
pub(super) fn ready_shared(
    store: &Store,
    config: &Config,
    shares: Shares,
    shared: Option<&crate::service::Shared>,
) -> Result<Output, CliError> {
    ready(
        shares.ready_list(store, config, store.ready_ordered()?, shared)?,
        &store.started()?,
        &store.milestone_order()?,
    )
}

/// `yard ticket ready`: each ticket's line and its priority, in start order,
/// with `started` on a ticket whose build has finished.
pub(super) fn ready(
    ready: Vec<(Ticket, Effective)>,
    started: &BTreeSet<TicketId>,
    milestones: &BTreeMap<String, Vec<String>>,
) -> Result<Output, CliError> {
    // A bug with no milestone in a repo that has milestones is one nobody
    // has triaged yet (order.md, Amendment 2026-12-10).
    let untriaged = |ticket: &Ticket| {
        ticket.kind == TicketKind::Bug
            && ticket.milestone.as_deref().is_none_or(str::is_empty)
            && milestones.contains_key(&ticket.repo)
    };
    let text = ready
        .iter()
        .map(|(ticket, effective)| {
            let mut line = format!(
                "{}\t{}",
                ticket_line(ticket),
                priority_text(ticket, effective)
            );
            if started.contains(&ticket.id) {
                line += "\tstarted";
            }
            if untriaged(ticket) {
                line += "\tuntriaged";
            }
            line
        })
        .collect::<Vec<_>>()
        .join("\n");
    let value = ready
        .iter()
        .map(|(ticket, effective)| {
            let mut value = serde_json::to_value(ticket)?;
            value["priority_effective"] = json!(effective.level);
            value["priority_from"] = json!(effective.from);
            value["started"] = json!(started.contains(&ticket.id));
            value["untriaged"] = json!(untriaged(ticket));
            Ok(value)
        })
        .collect::<Result<Vec<_>, serde_json::Error>>()?;
    Output::new(value, text)
}

/// A ticket's priority in words: the level in effect, its own when that
/// differs, the ticket it inherits from, and who set its own level and why.
/// `urgent (own normal, inherits from t-5), set by surveyor: tests fail`.
pub(super) fn priority_text(ticket: &Ticket, effective: &Effective) -> String {
    let mut text = effective.level.to_string();
    let mut notes = Vec::new();
    if effective.level != ticket.priority {
        notes.push(format!("own {}", ticket.priority));
    }
    if let Some(from) = effective.from {
        notes.push(format!("inherits from {from}"));
    }
    if !notes.is_empty() {
        text += &format!(" ({})", notes.join(", "));
    }
    if let Some(by) = &ticket.priority_by {
        text += &format!(", set by {by}");
        if let Some(why) = &ticket.priority_why {
            text += &format!(": {why}");
        }
    }
    text
}

/// `yard ticket list`: a line per ticket, with its labels when it has any,
/// so a ticket a self-improvement run filed shows `improve`.
pub(super) fn tickets(tickets: Vec<Ticket>) -> Result<Output, CliError> {
    let text = tickets
        .iter()
        .map(|ticket| match ticket.labels.is_empty() {
            true => ticket_line(ticket),
            false => format!(
                "{}\tlabels: {}",
                ticket_line(ticket),
                ticket.labels.join(",")
            ),
        })
        .collect::<Vec<_>>()
        .join("\n");
    Output::new(tickets, text)
}

pub(crate) fn ticket_line(ticket: &Ticket) -> String {
    let state = word(&ticket.state).unwrap_or_default();
    let kind = word(&ticket.kind).unwrap_or_default();
    let (id, repo, title) = (ticket.id, &ticket.repo, &ticket.title);
    format!("{id}\t{state}\t{kind}\t{repo}\t{title}")
}

pub(super) fn event_line(event: &EventRow) -> String {
    let EventRow {
        seq,
        name,
        payload,
        at,
        ..
    } = event;
    format!("{seq}\t{}\t{name}\t{payload}", at.0)
}

pub(super) fn ids(tickets: &[TicketId]) -> String {
    let names: Vec<String> = tickets.iter().map(TicketId::to_string).collect();
    names.join(", ")
}

/// The word a snake_case enum serializes to.
pub(crate) use crate::values::text::word;
