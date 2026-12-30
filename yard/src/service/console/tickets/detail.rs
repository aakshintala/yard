//! Ticket detail reads for the console API. Edit this module for a ticket's
//! detail, review, timeline, parks, edges, or associated threads.

use super::body::other_sections;
use super::words::{capitalised, current, stop};
use super::*;
use crate::conductor::ParkReport;
use crate::config::Models;
use crate::service::console::phases::{Tail, phases, shown};
use crate::store::{Cause, FindingState, PostFilter, PostKind, Spent, UNKNOWN_FILER};
use crate::types::FindingId;

/// `GET /api/tickets/{id}`; `None` for a ticket the store does not have. Any
/// ticket it has is shown, listed or not.
pub(crate) fn one(
    store: &Store,
    models: &Models,
    id: TicketId,
) -> Result<Option<Value>, StoreError> {
    let ticket = match store.ticket(id) {
        Ok(ticket) => ticket,
        Err(StoreError::NoTicket(_)) => return Ok(None),
        Err(error) => return Err(error),
    };
    let ready: Vec<TicketId> = store.ready_list()?.iter().map(|t| t.id).collect();
    detail(store, models, &read(store, ticket, &ready)?, &ready).map(Some)
}

fn detail(
    store: &Store,
    models: &Models,
    read: &Read,
    ready: &[TicketId],
) -> Result<Value, StoreError> {
    let ticket = &read.ticket;
    let mut value = summary(read, &store.effective_priorities()?);
    let host = store.runs(ticket.id)?.pop().map(|run| run.host);
    let pr = read.facts.pr.map(|pr| pr.0);
    let issue = ticket.github_issue.map(|issue| issue.0);
    let link = |kind: &str, n: Option<i64>| {
        n.map(|n| format!("https://github.com/{}/{kind}/{n}", ticket.repo))
    };
    let question = store
        .read_posts(&PostFilter {
            addressee: OWNER,
            after: 0,
            kind: Some(PostKind::Question),
            open_questions: true,
        })?
        .into_iter()
        .find(|post| post.ticket == Some(ticket.id))
        .map(|post| post.id);
    // Nothing records that one decision replaces another yet: `replaced_by`
    // is null until it does.
    let asked = store.asked_texts(ticket.id)?;
    let decisions: Vec<Value> = store
        .decisions(ticket.id)?
        .iter()
        .map(|decision| {
            json!({
                "id": decision.name(),
                "text": decision.text,
                "kind": decision.kind,
                "decided_by": decision.decided_by,
                "ratified_by": decision.ratified_by,
                "at": decision.at.0,
                "replaced_by": null,
                "asked": asked.get(&decision.n),
            })
        })
        .collect();
    let rows = shown(store, ticket.id)?;
    let events: Vec<Event> = rows.iter().map(Event::lenient).collect();
    let (findings, round_causes) = rounds(store, read, &events)?;
    let without_session = store.jobs_without_session(ticket.id)?;
    let holds = store.holds(ticket.id)?;
    let fields = json!({
        "host": host.as_deref().map(crate::config::shown_host),
        "pr": pr,
        "pr_url": link("pull", pr),
        "issue": issue,
        "issue_url": link("issues", issue),
        "problem": section(&ticket.body, "problem"),
        "after": section(&ticket.body, "after this"),
        "intro": intro(&ticket.body),
        "sections": other_sections(&ticket.body),
        "filed_by": (ticket.filed_by != UNKNOWN_FILER).then_some(&ticket.filed_by),
        "body": ticket.body,
        "hold": holds.first(),
        "holds": holds,
        "repo_milestones": store.milestone_names(&ticket.repo)?,
        "repo_labels": store.repo_ticket_labels(&ticket.repo)?,
        "revision": ticket.revision,
        "review": review(store, models, read, &rows)?,
        "rounds": read.facts.fixes,
        "findings": findings,
        "round_causes": round_causes,
        "note": null,
        "done_when": done_when(&ticket.body),
        // Whether the heading is there: with no list under it, `done_when` is
        // empty as it is with no heading.
        "has_done_when": section(&ticket.body, "done when").is_some(),
        "phases": phases(store, ticket.id, ticket.created_at, read.last_at, &rows, &events, tail(store, read)?)?,
        // When it closed: its last `after_merge.done` or `close.requested`.
        "closed_at": read.closed_at.map(|at| at.0),
        "park": park(store, read)?,
        "blocked_by": edges(store, &store.blocked_by(ticket.id)?, ready)?,
        "blocks": edges(store, &store.blocks(ticket.id)?, ready)?,
        "question": question,
        "decisions": decisions,
        "threads": super::threads(store, ticket.id)?,
        "comments": comments(store, ticket)?,
        // The shelves it is on (console-api.md, The channel's shelf).
        "shelves": super::super::shelf::of_ticket(store, ticket.id)?,
        "spend": Spent::of(&store.jobs(ticket.id)?),
        "jobs_without_session": without_session.len(),
        "checks_without_session": without_session
            .iter()
            .filter(|job| job.kind == JobKind::Check)
            .count(),
        "external": external(store, ticket)?,
        // Its merge hold (move.md, section 3), or null.
        "merge_hold": store.merge_hold(ticket.id)?,
        // Why it waits now (worker.md section 6b), or null.
        "waiting": store
            .shown_wait(ticket.id)?
            .map_or(Value::Null, |waiting| waiting.shown_json()),
    });
    if let (Value::Object(value), Value::Object(fields)) = (&mut value, fields) {
        value.extend(fields);
    }
    // Roles work it by hand, no lane (parks.md, "Tickets no lane works");
    // absent when unmarked.
    if ticket.run_mark {
        value["run"] = json!(true);
    }
    Ok(value)
}

/// The ticket's comment thread: its root once a comment opened it, the role
/// the next comment goes to, and how many posts it holds.
fn comments(store: &Store, ticket: &Ticket) -> Result<Value, StoreError> {
    let topic = store.comment_thread(ticket.id)?;
    let count = match topic {
        Some(root) => store.comment_count(root)?,
        None => 0,
    };
    Ok(json!({
        "topic": topic,
        "to": store.comment_role(&ticket.repo),
        "count": count,
    }))
}

/// The threads with a post naming the ticket (console-api.md, Amendment
/// 22, "Channels are not tied to tickets"), with its comment thread, oldest first: each one's root,
/// title and place, which is `#<slug>` for a channel, the role's name for a
/// Direct thread, else `General` (the topic endpoints' rule, `Thread::place`).
pub(in crate::service::console) fn threads(
    store: &Store,
    ticket: TicketId,
) -> Result<Vec<Value>, StoreError> {
    let mut threads = Vec::new();
    let mut roots = store.topics_naming(ticket)?;
    // The comment thread is the ticket's whether or not a post in it names it.
    if let Some(root) = store.comment_thread(ticket)?
        && let Err(at) = roots.binary_search(&root)
    {
        roots.insert(at, root);
    }
    for root in roots {
        let (title, place) = super::super::topics::title_and_place(store, root)?;
        threads.push(json!({ "topic": root, "title": title, "place": place }));
    }
    Ok(threads)
}

/// The review, once one is recorded: its tier, its reviewers by display
/// name, the newest round and the findings open and closed.
fn review(
    store: &Store,
    models: &Models,
    read: &Read,
    rows: &[EventRow],
) -> Result<Value, StoreError> {
    // `facts.reviewed` clears when a new head is adopted, until its review
    // runs; the record of a review stays.
    if !rows.iter().any(|row| row.name == "review.done") {
        return Ok(Value::Null);
    }
    let mut reviewers: Vec<String> = Vec::new();
    for job in store.jobs(read.ticket.id)? {
        if !matches!(job.kind, JobKind::Review | JobKind::Behaviour) {
            continue;
        }
        let name = match (&job.model, job.family) {
            // The entry the job ran from names it; no other entry does.
            (Some(model), _) => job
                .tier
                .and_then(|tier| models.display(job.kind, tier, model))
                .unwrap_or(model)
                .to_string(),
            (None, Some(family)) => family,
            (None, None) => continue,
        };
        if !reviewers.contains(&name) {
            reviewers.push(name);
        }
    }
    let (tier, words) = match read.facts.tier(read.ticket.tier) {
        crate::types::Tier::Small => ("small", "quick"),
        crate::types::Tier::Normal => ("standard", "standard"),
        crate::types::Tier::Deep => ("deep", "thorough"),
    };
    let (open, closed) = store.finding_counts(read.ticket.id)?;
    Ok(json!({
        "tier": tier,
        "tier_words": words,
        "reviewers": reviewers,
        // The first review is round 1; each fix round opens the next.
        "round": read.facts.fixes + 1,
        "findings_open": open,
        "findings_closed": closed,
    }))
}

/// Each finding with its cause and the rounds it was raised and closed in,
/// and each fix round's causes (`docs/design/review-rounds.md`, section 1e).
/// Round `n` is the `n`th `fix.done`: a finding raised by the first review
/// is raised in round 0, one a verify adds in the round of the fix it
/// verified. A finding closes in the round of the verify that was sent it
/// and left it out of `open`, or of the settle that names it; `closed` is
/// null while the store shows it open. A round sent `n` findings gives
/// 1/`n` of itself to each one's cause as the store reads now; a round sent
/// none (a CI fix) has no causes.
fn rounds(store: &Store, read: &Read, events: &[Event]) -> Result<(Value, Value), StoreError> {
    let stored = store.findings(read.ticket.id)?;
    let mut raised: BTreeMap<FindingId, u32> = BTreeMap::new();
    let mut closed: BTreeMap<FindingId, u32> = BTreeMap::new();
    let mut sent_by_round: Vec<Vec<FindingId>> = Vec::new();
    for event in events {
        let round = sent_by_round.len() as u32;
        match event {
            Event::Reviewed { findings, .. } => {
                for id in findings {
                    raised.entry(*id).or_insert(round);
                }
            }
            Event::Fixed { findings, .. } => sent_by_round.push(findings.clone()),
            Event::VerifyFindingsKept { findings, .. } => {
                for id in findings {
                    raised.entry(*id).or_insert(round);
                }
            }
            Event::Verified { open, .. } => {
                // A verify is sent every finding open when it starts: those
                // raised and not closed yet, and not the ones it adds.
                let sent: Vec<FindingId> = raised
                    .keys()
                    .filter(|id| !closed.contains_key(id))
                    .copied()
                    .collect();
                for id in sent.iter().filter(|id| !open.contains(id)) {
                    closed.entry(*id).or_insert(round);
                }
                for id in open {
                    raised.entry(*id).or_insert(round);
                }
            }
            Event::FindingsSettled { findings, .. } => {
                for id in findings {
                    closed.entry(*id).or_insert(round);
                }
            }
            Event::FindingDeferred { finding, .. } => {
                closed.entry(*finding).or_insert(round);
            }
            _ => {}
        }
    }
    let findings: Vec<Value> = stored
        .iter()
        .map(|finding| {
            let open = finding.state == FindingState::Open;
            json!({
                "id": finding.id.0,
                "cause": finding.cause,
                "state": finding.state,
                "text": finding.body.lines().next().unwrap_or(""),
                "raised": raised.get(&finding.id).copied().unwrap_or(0),
                "closed": if open { None } else { closed.get(&finding.id).copied() },
            })
        })
        .collect();
    let cause_of = |id: &FindingId| {
        stored
            .iter()
            .find(|finding| finding.id == *id)
            .map_or(Cause::Implementation, |finding| finding.cause)
    };
    let round_causes: Vec<Value> = sent_by_round
        .iter()
        .enumerate()
        .map(|(n, sent)| {
            let mut causes: Vec<(Cause, f64)> = Vec::new();
            for id in sent {
                let cause = cause_of(id);
                let share = 1.0 / sent.len() as f64;
                match causes.iter_mut().find(|(seen, _)| *seen == cause) {
                    Some((_, total)) => *total += share,
                    None => causes.push((cause, share)),
                }
            }
            let causes: Vec<Value> = causes
                .iter()
                .map(|(cause, share)| json!({ "cause": cause, "share": share }))
                .collect();
            json!({ "round": n + 1, "causes": causes })
        })
        .collect();
    Ok((Value::Array(findings), Value::Array(round_causes)))
}

/// Where the ticket is now, for its last phase: what it is doing in
/// flight, why it parked, or what an open ticket that is not claimed waits
/// on.
fn tail(store: &Store, read: &Read) -> Result<Tail, StoreError> {
    let (position, _) = position(read);
    let (state, outcome) = match read.group {
        Some(Group::Done) => ("done", None),
        Some(Group::Parked) => ("parked", Some(capitalised(&position))),
        // Not ready and blocked by no open ticket: held (order.md).
        None if read.blockers.is_empty() => {
            let holds: Vec<String> = store
                .holds(read.ticket.id)?
                .iter()
                .map(|hold| held(store, hold))
                .collect();
            let waits = match holds.is_empty() {
                true => capitalised(&position),
                false => format!("Held {}", holds.join(" and ")),
            };
            ("now", Some(waits))
        }
        _ => ("now", Some(capitalised(&position))),
    };
    let names: Vec<String> = external(store, &read.ticket)?
        .into_iter()
        .map(|hold| hold.name)
        .collect();
    let outcome = match (names.is_empty(), outcome) {
        (true, outcome) => outcome,
        (false, outcome) => {
            let waits = format!("waiting on {}", names.join(", "));
            // "Held" alone says no more than what it waits on.
            Some(match outcome.filter(|said| said != "Held") {
                Some(said) => format!("{said}; {waits}"),
                None => capitalised(&waits),
            })
        }
    };
    let running =
        (read.group == Some(Group::Flight)).then(|| (current(read), capitalised(&doing(read))));
    Ok(Tail {
        state,
        outcome,
        running,
    })
}

/// A hold in a few words, after "Held".
fn held(store: &Store, hold: &Hold) -> String {
    match hold {
        Hold::Date { until } => format!("until {}", store.hold_end(*until)),
        Hold::Sighting => "until the next sighting on its issue".to_string(),
        Hold::Issue { issue } => format!("until issue #{issue} closes"),
    }
}

/// What a `spend.stopped` payload says, by the measure the brake used. A stop
/// recorded before `measure` counted tokens.
fn spend_seen(payload: &Value) -> String {
    let cost = |field: &str| payload[field].as_f64().unwrap_or_default();
    // What yardd was about to do when the brake stopped it.
    let note = match payload["note"].as_str() {
        Some(note) => format!(" {note}"),
        None => String::new(),
    };
    let seen = match payload["measure"].as_str() {
        Some("cost") => format!(
            "${:.2} spent, {:.0}% of it estimated; the median of merged tickets is ${:.2}",
            cost("cost_usd"),
            cost("estimated_share") * 100.0,
            cost("median_cost_usd"),
        ),
        _ => format!(
            "{} tokens spent; the median of merged tickets is {}",
            payload["tokens"], payload["median_tokens"]
        ),
    };
    seen + &note
}

fn park(store: &Store, read: &Read) -> Result<Value, StoreError> {
    // Its taker is the addressee of the park's open topic, so a moved park
    // names the role it moved to.
    let who = || -> Result<Value, StoreError> {
        Ok(store
            .open_park(read.ticket.id)?
            .map_or(Value::Null, |topic| json!(topic.addressee)))
    };
    let mut park = match stop(read) {
        Some(Event::Parked(ParkReport {
            step, reason, seen, ..
        })) => json!({
            "step": step.to_string(),
            "reason": capitalised(park_reason(reason)),
            "seen": seen,
            "who": who()?,
        }),
        Some(Event::Other { payload, .. }) => json!({
            "step": current(read).to_string(),
            "reason": "Stopped by the spend brake",
            "seen": spend_seen(&payload),
            "who": who()?,
        }),
        _ => Value::Null,
    };
    // Null but on a park a `yard job stop --until` holds.
    if park.is_object() {
        park["sweep_wait"] = json!(store.stop_sweep_wait(read.ticket.id)?);
        let until = store.pending_until(read.ticket.id)?;
        park["unparks"] = json!(until.map(|trigger| format!("unparks when {trigger}")));
    }
    Ok(park)
}

/// `blocked_by[]` or `blocks[]`: each ticket as `{ticket, title, state}`,
/// `state` being its `group` as the list gives it.
fn edges(store: &Store, ids: &[TicketId], ready: &[TicketId]) -> Result<Vec<Value>, StoreError> {
    ids.iter()
        .map(|id| {
            let other = read(store, store.ticket(*id)?, ready)?;
            Ok(json!({
                "ticket": id.to_string(),
                "title": other.ticket.title,
                "state": other.group.map(Group::word),
            }))
        })
        .collect()
}
