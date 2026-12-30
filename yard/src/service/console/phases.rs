//! A ticket's activity in phases, as `GET /api/tickets/{id}` gives it in
//! `phases[]` (`docs/design/console-api.md`, "The ticket page"): Filed, then
//! one phase per entry of a stage (Build, Review round 1, Fix, Review round
//! 2, Merged), so a stage entered twice is two phases. Each step is an
//! activity entry with `stands_out`.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};

use super::tickets::step_text;
use crate::conductor::{Event, Step};
use crate::dispatcher::SPEND_STOPPED;
use crate::ports::job_runner::JobKind;
use crate::store::{EventRow, Finding, FindingState, PARK_MOVED, ReviewKind, Store, StoreError};
use crate::types::{FindingId, JobId, TicketId, Timestamp};

/// Where the ticket is now, which its events alone do not say.
pub(super) struct Tail {
    /// The last phase's state unless it is Merged: `now` for an open
    /// ticket, `parked` or `done`.
    pub(crate) state: &'static str,
    /// The last phase's outcome while it is `now` or `parked`.
    pub(crate) outcome: Option<String>,
    /// For a ticket in flight: the step it is at and what it is doing, drawn
    /// as a `running` step.
    pub(crate) running: Option<(Step, String)>,
}

struct Phase {
    name: String,
    from: Timestamp,
    outcome: Option<String>,
    steps: Vec<Value>,
}

impl Phase {
    fn new(name: &str, from: Timestamp) -> Phase {
        Phase {
            name: name.to_string(),
            from,
            outcome: None,
            steps: Vec::new(),
        }
    }
}

/// The events a phase never shows, though this build knows them.
const SILENT: [&str; 20] = [
    "after_merge.branch_deleted",
    "after_merge.check_worktree_removed",
    "after_merge.issue_closed",
    "after_merge.noted",
    "after_merge.pr_closed",
    "after_merge.worktree_removed",
    "check.compared",
    "check.direct",
    "check.merge_repair_granted",
    "check.started",
    "check.superseded",
    "check.to_fix",
    "ci.history_read",
    "ci_failed.seen",
    "host_check.completed",
    "host_check.failed",
    "host_check.lost",
    "host_check.worktree_made",
    "member.parked",
    "workflow_merge.check_carried",
];

/// The events of `ticket` that [`phases`] can show, oldest first: its others
/// are not read, however many it has.
pub(super) fn shown(store: &Store, ticket: TicketId) -> Result<Vec<EventRow>, StoreError> {
    let names = store.event_names(ticket)?;
    let names: Vec<&str> = names
        .iter()
        .map(String::as_str)
        .filter(|name| shows(name))
        .collect();
    store.events_named(ticket, &names)
}

fn shows(name: &str) -> bool {
    match name {
        SPEND_STOPPED | PARK_MOVED | "notice.sent" | "tier.set" | "placement.moved" => true,
        _ => Event::known(name) && !SILENT.contains(&name),
    }
}

/// The ticket's phases, oldest first, from the events [`shown`] gives.
/// `last_at` is when its last event of any kind was written.
pub(super) fn phases(
    store: &Store,
    ticket: TicketId,
    filed: Timestamp,
    last_at: Option<Timestamp>,
    rows: &[EventRow],
    events: &[Event],
    tail: Tail,
) -> Result<Vec<Value>, StoreError> {
    let jobs: BTreeMap<JobId, (String, JobKind)> = store
        .jobs(ticket)?
        .into_iter()
        .map(|job| (job.id, (job.key, job.kind)))
        .collect();
    let findings: BTreeMap<FindingId, Finding> = store
        .findings(ticket)?
        .into_iter()
        .map(|finding| (finding.id, finding))
        .collect();
    // A ruled unpark names its decision; the line shows the decision's text.
    let rulings: BTreeMap<String, String> = store
        .decisions(ticket)?
        .into_iter()
        .map(|decision| (decision.name(), decision.text))
        .collect();
    let mut phases = vec![Phase::new("Filed", filed)];
    phases[0]
        .steps
        .push(entry(filed, "filed", "Filed".to_string()));
    let mut fixes = 0;
    let mut merged = false;
    let mut shown: BTreeSet<FindingId> = BTreeSet::new();
    let families = on_author_family(&jobs, events);
    for (n, (event, row)) in events.iter().zip(rows).enumerate() {
        let last = &phases[phases.len() - 1].name;
        if let Some(name) = entered(event, last, fixes, merged) {
            let mut phase = Phase::new(&name, row.at);
            if let Event::Merged { pr, .. } = event {
                phase.outcome = Some(format!("PR #{}", pr.0));
            }
            phases.push(phase);
        }
        match event {
            Event::Fixed { .. } => fixes += 1,
            Event::Merged { .. } => merged = true,
            _ => {}
        }
        let Some(mut text) = start_text(&jobs, event).or_else(|| step_text(event)) else {
            continue;
        };
        if let Event::Unparked {
            ruling: Some(name), ..
        } = event
            && let Some(said) = rulings.get(name)
            && let Some(head) = text.strip_suffix(name.as_str())
        {
            text = format!("{head}{said} ({name})");
        }
        if let Some(wrote) = families.get(&n) {
            text = format!("{text}, {wrote}");
        }
        let mut step = entry(row.at, &row.name, text);
        stands_out(store, &jobs, event, &mut step)?;
        // Filed is always there, so the index is in range.
        let at = phases.len() - 1;
        let steps = &mut phases[at].steps;
        steps.push(step);
        let raised: &[FindingId] = match event {
            Event::Reviewed { findings, .. } => findings,
            Event::Verified { open, .. } => open,
            _ => &[],
        };
        for id in raised {
            if let Some(finding) = findings.get(id).filter(|_| shown.insert(*id)) {
                steps.push(finding_step(row.at, finding));
            }
        }
    }
    if let Some((step, text)) = tail.running {
        let at = last_at.unwrap_or(filed);
        let last = &phases[phases.len() - 1].name;
        if let Some(name) = running_phase(step, last, fixes) {
            phases.push(Phase::new(&name, at));
        }
        let current = phases.len() - 1;
        phases[current].steps.push(entry(at, "running", text));
    }
    let count = phases.len();
    let froms: Vec<Timestamp> = phases.iter().map(|phase| phase.from).collect();
    Ok(phases
        .into_iter()
        .enumerate()
        .map(|(n, phase)| {
            let last = n + 1 == count;
            let state = match (phase.name.as_str(), last) {
                ("Merged", _) => "merged",
                (_, false) => "done",
                (_, true) => tail.state,
            };
            let open = matches!(state, "now" | "parked");
            let to = match (last, open) {
                (false, _) => Some(froms[n + 1].0),
                (true, true) => None,
                (true, false) => phase.steps.last().and_then(|step| step["at"].as_i64()),
            };
            let outcome = match open {
                true => tail.outcome.clone(),
                false => phase.outcome.clone().or_else(|| said(&phase.steps)),
            };
            json!({
                "name": phase.name,
                "state": state,
                "from": phase.from.0,
                "to": to,
                "outcome": outcome,
                "steps": phase.steps,
            })
        })
        .collect())
}

/// What to add to the step where a job that ran on an author's family ended
/// (`author_family` of its latest pick), by the step's index in `events`: its
/// result, else the last record of its end.
fn on_author_family(
    jobs: &BTreeMap<JobId, (String, JobKind)>,
    events: &[Event],
) -> BTreeMap<usize, &'static str> {
    let mut picked: BTreeSet<JobId> = BTreeSet::new();
    let mut ends: BTreeMap<JobId, (bool, usize)> = BTreeMap::new();
    for (n, event) in events.iter().enumerate() {
        let (job, result) = match event {
            Event::JobModelPicked {
                job, author_family, ..
            } => {
                match author_family {
                    true => picked.insert(*job),
                    false => picked.remove(job),
                };
                continue;
            }
            Event::Reviewed { job, .. }
            | Event::Verified { job, .. }
            | Event::PlanVerified { job, .. } => (job, true),
            Event::JobEnded { job, .. }
            | Event::JobRetried { job, .. }
            | Event::JobStopped { job, .. } => (job, false),
            _ => continue,
        };
        if ends.get(job).is_none_or(|(had, _)| result || !had) {
            ends.insert(*job, (result, n));
        }
    }
    picked
        .iter()
        .filter_map(|job| {
            let (_, n) = ends.get(job)?;
            let wrote = match jobs.get(job) {
                Some((_, JobKind::PlanVerify)) => "on a family that wrote the plan",
                _ => "on a family that wrote the change",
            };
            Some((*n, wrote))
        })
        .collect()
}

/// A job's start, which `step_text` leaves out for it names no job: the kind
/// of job, and for a model job the model it was picked on.
fn start_text(jobs: &BTreeMap<JobId, (String, JobKind)>, event: &Event) -> Option<String> {
    let (job, model) = match event {
        Event::JobStarted { job, .. } => (job, None),
        Event::JobModelPicked { job, model, .. } => (job, Some(model)),
        _ => return None,
    };
    let kind = jobs.get(job).map_or("Job".to_string(), |(_, kind)| {
        let name = kind.to_string().replace('-', " ");
        let mut chars = name.chars();
        chars.next().map_or(name.clone(), |first| {
            first.to_uppercase().chain(chars).collect()
        })
    });
    Some(match model {
        Some(model) => format!("{kind} job started on {model}"),
        None => format!("{kind} job started"),
    })
}

/// The phase `event` enters, when it starts one: a claim ends Filed, a
/// review or verify of a new round starts that round, every fix is a phase
/// of its own, and a merge, or a close with no merge, is the last.
fn entered(event: &Event, last: &str, fixes: u32, merged: bool) -> Option<String> {
    let name = match event {
        Event::Claimed { .. } if last == "Filed" || last == "Closed" => "Build".to_string(),
        Event::Reviewed { kind, .. } if *kind != ReviewKind::Merge => review(fixes),
        Event::Verified { .. } => review(fixes),
        Event::Fixed { .. } | Event::CheckFixed { .. } => return Some("Fix".to_string()),
        Event::Merged { .. } => "Merged".to_string(),
        Event::CloseRequested { .. } if !merged => "Closed".to_string(),
        _ => return None,
    };
    (name != last).then_some(name)
}

/// The phase the step a ticket in flight is at belongs to, when it is not
/// the last one already.
fn running_phase(step: Step, last: &str, fixes: u32) -> Option<String> {
    let name = match step {
        Step::Review | Step::Verify => review(fixes),
        Step::Fix => "Fix".to_string(),
        Step::Merge | Step::AfterMerge => return None,
        _ if last == "Filed" || last == "Closed" => "Build".to_string(),
        _ => return None,
    };
    (name != last).then_some(name)
}

fn review(fixes: u32) -> String {
    format!("Review round {}", fixes + 1)
}

/// A phase's outcome once it is done: its last step that stands out, else
/// its last step.
fn said(steps: &[Value]) -> Option<String> {
    steps
        .iter()
        .rev()
        .find(|step| !step["stands_out"].is_null())
        .or(steps.last())
        .and_then(|step| step["text"].as_str())
        .map(str::to_string)
}

/// A routine step of yardd's. Every step carries `run`, `finding` and
/// `reason`, null unless it stands out as their kind.
fn entry(at: Timestamp, kind: &str, text: String) -> Value {
    json!({
        "at": at.0,
        "source": "yardd",
        "kind": kind,
        "text": text,
        "post": null,
        "stands_out": null,
        "run": null,
        "finding": null,
        "reason": null,
    })
}

/// Mark `step` as standing out when `event` is a failure, a park or a
/// role's action.
fn stands_out(
    store: &Store,
    jobs: &BTreeMap<JobId, (String, JobKind)>,
    event: &Event,
    step: &mut Value,
) -> Result<(), StoreError> {
    if let Some(job) = failed(event) {
        // The session run whose log the failure links; a check job, or a
        // failure no job made, has none.
        let run = match job.and_then(|job| jobs.get(&job)) {
            Some((key, _)) => store.session_run(key)?.map(|run| run.id),
            None => None,
        };
        step["stands_out"] = json!("failure");
        step["run"] = json!(run);
    } else if matches!(event, Event::Parked(_))
        || matches!(event, Event::Other { name, .. } if name == SPEND_STOPPED)
    {
        step["stands_out"] = json!("park");
    } else if let Event::Other { name, payload } = event
        && name == "notice.sent"
    {
        // The notice's post, for the reader who wants it whole.
        step["post"] = payload["post"].clone();
    } else if let Some((by, reason)) = action(event) {
        step["stands_out"] = json!("action");
        step["source"] = json!(by);
        step["reason"] = json!(reason);
    }
    Ok(())
}

/// For a failure, the job that failed, if a job did.
fn failed(event: &Event) -> Option<Option<JobId>> {
    match event {
        Event::CheckFailed { job, .. }
        | Event::CommandFailed { job, .. }
        | Event::CheckFileSizeOnly { job, .. } => Some(Some(*job)),
        Event::CiFailed { .. }
        | Event::RerunRequested { .. }
        | Event::MergeCheckFailed { .. }
        | Event::MergeRefused { .. } => Some(None),
        _ => None,
    }
}

/// For a role's action, the role and its reason, if it gave one. An
/// unpark with no `by` is yardd's own and routine.
fn action(event: &Event) -> Option<(&str, Option<String>)> {
    let (by, reason) = match event {
        Event::Unparked { by, ruling, .. } => (by, ruling.clone()),
        Event::FindingsSettled {
            by, cause, ruling, ..
        } => (
            by,
            ruling.clone().or_else(|| {
                cause
                    .as_ref()
                    .and_then(|cause| json!(cause).as_str().map(str::to_string))
            }),
        ),
        Event::TicketPlaced { by, decision, .. } => (by, Some(decision.clone())),
        Event::JobStopped { by, why, .. } => (by, why.clone()),
        Event::CloseRequested { by, reason } => (by, Some(reason.clone())),
        Event::HeadAdopted { by, note, .. } => (by, Some(note.clone())),
        Event::SecondReviewApproved { role, .. } => (role, None),
        Event::QuestionsAnswered { by }
        | Event::QuestionAnswered { by, .. }
        | Event::DiagnoseAgain { by }
        | Event::CaptureFiled { by, .. }
        | Event::RoundsAcknowledged { by }
        | Event::TicketReopened { by } => (by, None),
        _ => return None,
    };
    let reason = reason.filter(|reason| !reason.is_empty());
    (!by.is_empty() && by != "yardd").then_some((by.as_str(), reason))
}

/// A finding a review or verify raised, as a step of its own.
fn finding_step(at: Timestamp, finding: &Finding) -> Value {
    let text = finding.body.lines().next().unwrap_or("").to_string();
    let resolution = match (finding.state, finding.follow_up) {
        (FindingState::Open, _) => "Open".to_string(),
        (_, Some(ticket)) => format!("Deferred to {ticket}"),
        _ => "Closed".to_string(),
    };
    let mut step = entry(at, "finding", text.clone());
    step["stands_out"] = json!("finding");
    // Every recorded finding blocks the merge: a reviewer's notes are not
    // stored as findings.
    step["finding"] = json!({
        "severity": "blocks",
        "file": file(&text),
        "text": text,
        "resolution": resolution,
    });
    step
}

/// The file a finding's first line starts with, as in
/// "`src/a.rs:12`: ...": the path before its first `:`, when it reads as
/// one.
fn file(line: &str) -> Option<String> {
    let first = line.split_whitespace().next()?.trim_matches('`');
    let path = first.split(':').next()?.trim_matches('`');
    (first.contains(':') && (path.contains('/') || path.contains('.'))).then(|| path.to_string())
}

#[cfg(test)]
mod tests {
    use super::{entry, file, shows, stands_out, start_text, step_text};
    use crate::conductor::Event;
    use crate::types::Timestamp;
    use serde_json::json;

    #[test]
    fn every_event_a_phase_has_words_for_is_read() {
        for event in crate::ticket_state::position::corpus() {
            let known = !matches!(event, Event::Unknown | Event::Other { .. });
            let words = start_text(&Default::default(), &event).or_else(|| step_text(&event));
            if known {
                let (name, _) = event.to_row().unwrap();
                assert_eq!(shows(&name), words.is_some(), "{name}");
            }
        }
        assert!(!shows("ticket.edited"));
    }

    #[test]
    fn a_notice_step_links_its_post() {
        let event = Event::Other {
            name: "notice.sent".to_string(),
            payload: json!({"to": "coordinator", "post": 42, "headline": "h", "body": "h"}),
        };
        let mut step = entry(Timestamp(1), "notice.sent", "h".to_string());
        let store = crate::store::testing::store().0;
        stands_out(&store, &Default::default(), &event, &mut step).unwrap();
        assert_eq!(step["post"], 42);
    }

    #[test]
    fn a_findings_file_is_the_path_its_first_line_starts_with() {
        assert_eq!(file("src/a.rs:12: off by one"), Some("src/a.rs".into()));
        assert_eq!(
            file("`yard/b.md:3`: says two things"),
            Some("yard/b.md".into())
        );
        assert_eq!(file("main.rs: no test"), Some("main.rs".into()));
        assert_eq!(file("The fix misses: a case"), None);
        assert_eq!(file(""), None);
    }
}
