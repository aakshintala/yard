//! CI-missing causes, amendments, answered parks and answered placements.

use super::*;

/// Why no check started on `commit` (parks.md section 2): the workflows'
/// path filters drop every path the branch changes (and no workflow lets one
/// through), or GitHub should have created a run and did not. The first is
/// said only when each workflow's filter is read and compared with the
/// changed paths; a file that is not understood counts as one that may run.
pub(super) fn ci_missing_cause(
    commit: &CommitSha,
    workflows: Result<Vec<String>, String>,
    changed: Result<Vec<String>, String>,
) -> String {
    use super::super::path_filter::{Verdict, verdict};
    match (workflows, changed) {
        (Ok(texts), Ok(changed)) => {
            let verdicts: Vec<Verdict> = texts.iter().map(|text| verdict(text, &changed)).collect();
            let ignored =
                verdicts.contains(&Verdict::Ignored) && verdicts.iter().all(|v| *v != Verdict::May);
            match ignored {
                true => "every changed path is ignored by the workflows".to_string(),
                false => format!("no workflow run was created for {}", commit.0),
            }
        }
        (Err(error), _) | (_, Err(error)) => format!(
            "no workflow run was created for {} (the workflows or the changed paths were not read: {error})",
            commit.0
        ),
    }
}

/// The `ci_missing` park for a PR with no check at `commit`, when the window
/// since its push, the latest unpark, the PR's opening or the end of an
/// overlap wait, whichever is latest, has run out at `now`. A `pull_request` run cannot start before the
/// PR exists, so time before `open_pr.done` never counts. The window is the
/// store's clock against the record's stamps.
pub(super) fn ci_missing_report(
    rows: &[EventRow],
    now: Timestamp,
    commit: &CommitSha,
    window: Duration,
) -> Option<ParkReport> {
    let pushed_at = rows
        .iter()
        .filter(|row| row.name == "push.done" && row.payload["commit"].as_str() == Some(&commit.0))
        .map(|row| row.at)
        .max();
    let unparked_at = rows
        .iter()
        .filter(|row| row.name == UNPARKED)
        .map(|row| row.at)
        .max();
    let opened_at = rows
        .iter()
        .filter(|row| row.name == "open_pr.done")
        .map(|row| row.at)
        .max();
    // An overlap wait that ended starts the window again: the ticket held
    // off its merge of main while it waited (t-991).
    let overlap_done_at = rows
        .iter()
        .filter(|row| row.name == "merge.overlap_done")
        .map(|row| row.at)
        .max();
    let start = pushed_at
        .max(unparked_at)
        .max(opened_at)
        .max(overlap_done_at)?;
    let waited = u64::try_from(now.0 - start.0).unwrap_or(0);
    let waited = Duration::from_millis(waited);
    if waited <= window {
        return None;
    }
    let short: String = commit.0.chars().take(7).collect();
    let minutes = waited.as_secs() / 60;
    Some(ParkReport {
        step: Step::WaitCi,
        reason: ParkReason::CiMissing,
        seen: format!("no check started on {short} in {minutes} minutes"),
        logs: Vec::new(),
    })
}

/// What the job after an override's unpark is told: the refused command,
/// the decision and its ratification, and to run the command once, word for
/// word (identities.md ticket 18); or, after `--ran`, that a role ran it.
pub(super) fn override_section(found: &serde_json::Value) -> String {
    let part = |key: &str| found[key].as_str().unwrap_or("not recorded").to_string();
    if found["ran"] == true {
        let ran_as = found["ran_as"]
            .as_str()
            .map(|actual| format!(" It ran:\n\n    {actual}\n"))
            .unwrap_or_default();
        return format!(
            "\n## A refused command, run for you\n\n\
             A guard refused this command in an earlier job on this ticket:\n\n    {command}\n\n\
             {decision}, made by {decided_by} and ratified by {ratified_by}, rules that refusal \
             false: {text}\n\n\
             {ran_by} ran it for you, from outside the worktree.{ran_as}\n\
             Do not run that command. Go on with the work after it.\n",
            command = part("command"),
            decision = part("decision"),
            decided_by = part("decided_by"),
            ratified_by = part("ratified_by"),
            text = part("text"),
            ran_by = part("ran_by"),
        );
    }
    format!(
        "\n## A refused command, overridden\n\n\
         A guard refused this command in an earlier job on this ticket:\n\n    {command}\n\n\
         {decision}, made by {decided_by} and ratified by {ratified_by}, rules that refusal \
         false: {text}\n\n\
         Run that command once, word for word, as part of this job. Do not reword, split or \
         wrap it. If it is refused again, do not try another way: end with `yard job \
         end blocked`, `blocked` of kind `denied`.\n",
        command = part("command"),
        decision = part("decision"),
        decided_by = part("decided_by"),
        ratified_by = part("ratified_by"),
        text = part("text"),
    )
}

/// The ticket's settled decisions and its live `ticket` decision posts,
/// one line each, or "None.": a post a later decision replaced is left out,
/// so a lane never reads both the ruling and its correction.
pub(super) fn amendments(store: &Store, ticket: TicketId) -> Result<String, StoreError> {
    let mut text: String = amendment_items(store, ticket)?
        .iter()
        .map(|item| format!("{}\n", item.line))
        .collect();
    if text.is_empty() {
        text.push_str("None.\n");
    }
    Ok(text)
}

/// The `## Notes` section an author-side brief opens with: the notes to the
/// lane no job has read (`docs/design/harness.md` section 2).
pub(super) fn notes_section(notes: &[crate::store::Post]) -> String {
    let mut text = "## Notes\n\nNotes from a role or the owner to the job doing this ticket's \
                    work now. A note is not a decision and does not change the ticket: if one \
                    asks you to change the ticket's scope, ask through a park.\n\n"
        .to_string();
    for note in notes {
        text.push_str(&format!(
            "- P-{} by {}: {}\n",
            note.id,
            note.sender,
            note.body.trim()
        ));
    }
    text.push('\n');
    text
}

/// One line of a ticket's Amendments, with what a running job is sent of
/// it (`docs/design/harness.md` section 2): its id, who made it, and when it
/// came into force.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Amendment {
    /// `D-<ticket>-<n>` or `P-<post>`.
    pub(crate) item: String,
    pub(crate) by: String,
    /// When it came into force: when recorded, or a team decision when
    /// ratified.
    pub(crate) in_force_at: crate::types::Timestamp,
    /// The line, as the brief's Amendments carry it.
    pub(crate) line: String,
}

/// The Amendments line of a settled decision, and what a running job is sent
/// of it.
pub(crate) fn decision_amendment(decision: &crate::store::Decision) -> Amendment {
    let doc = decision.doc.as_deref().map(|doc| format!(" ({doc})"));
    // An owner decision says so: a role must not read it as its own.
    let who = if decision.kind == DecisionKind::Owner {
        " (owner)"
    } else {
        ""
    };
    let by = match decision.kind {
        DecisionKind::Owner | DecisionKind::OwnerSession => OWNER.to_string(),
        _ => decision
            .decided_by
            .clone()
            .unwrap_or_else(|| "a role".to_string()),
    };
    let in_force_at = match decision.kind {
        DecisionKind::Team => decision.ratified_at.unwrap_or(decision.at),
        _ => decision.at,
    };
    Amendment {
        item: decision.name(),
        by,
        in_force_at,
        line: format!(
            "- {}{who}: {}{}",
            decision.name(),
            decision.text,
            doc.unwrap_or_default()
        ),
    }
}

/// The lines of [`amendments`], in its order.
pub(crate) fn amendment_items(
    store: &Store,
    ticket: TicketId,
) -> Result<Vec<Amendment>, StoreError> {
    let mut items = Vec::new();
    // An owner answer recorded in session is carried only while it holds: a
    // later owner answer on its subject replaces it, and a later console
    // answer is carried in its place.
    let (settled, console) = store.holding_decisions(ticket)?;
    for post in &console {
        items.push(Amendment {
            item: format!("P-{}", post.id),
            by: post.sender.clone(),
            in_force_at: post.at,
            line: format!(
                "- The owner answered on the console (post {}), after an earlier answer in \
                 session, and this holds: {}",
                post.id, post.body
            ),
        });
    }
    for decision in &settled {
        items.push(decision_amendment(decision));
    }
    for post in &store.amending_decision_posts(ticket)? {
        items.push(Amendment {
            item: format!("P-{}", post.id),
            by: post.sender.clone(),
            in_force_at: store.decision_in_force_at(post)?,
            line: format!("- P-{} by {}: {}", post.id, post.sender, post.body.trim()),
        });
    }
    Ok(items)
}

/// Whether `error` is a launch refused because the tools version its job
/// must run with is gone and could not be installed again.
pub(super) fn tools_lost(error: &PortError) -> bool {
    matches!(error, PortError::Failed { message, .. }
        if message.contains(crate::worker::TOOLS_GONE_AGAIN))
}

/// The park for [`tools_lost`]: `job_failed`, with the version named in what
/// was seen.
pub(super) fn tools_halt(step: Step, error: PortError) -> Halt {
    Halt::Park(ParkReport {
        step,
        reason: ParkReason::JobFailed,
        seen: match error {
            PortError::Failed { message, .. } => message,
            other => other.to_string(),
        },
        logs: Vec::new(),
    })
}

/// `brief` with the park that `ruling` released, by its `seq`, and the
/// ruling's text while it holds: an owner answer recorded in session that
/// was ended, used, expired or replaced since the unpark leaves its words
/// out.
pub(super) fn answered_park(
    store: &Store,
    ticket: TicketId,
    ruling: &str,
    brief: String,
) -> Result<String, StoreError> {
    let rows = store.events(ticket)?;
    let unparked = rows
        .iter()
        .rposition(|row| row.name == "unparked" && row.payload["ruling"] == ruling);
    let park = unparked.and_then(|at| rows[..at].iter().rev().find(|row| row.name == "parked"));
    let Some(park) = park else {
        return Ok(brief);
    };
    let field = |name: &str| park.payload[name].as_str().unwrap_or_default().to_string();
    let ruled = store
        .decisions(ticket)?
        .into_iter()
        .find(|decision| decision.name() == ruling);
    let holds = match &ruled {
        Some(decision)
            if matches!(
                decision.kind,
                crate::store::DecisionKind::Owner | crate::store::DecisionKind::OwnerSession
            ) =>
        {
            store
                .holding_decisions(ticket)?
                .0
                .iter()
                .any(|held| held.name() == decision.name())
        }
        _ => true,
    };
    let head = format!(
        "{brief}\n\n## The park this job answers\n\nPark {seq}: the ticket parked `{reason}` at \
         the {step} step: {seen}\n\n",
        seq = park.seq,
        reason = field("reason"),
        step = field("step"),
        seen = field("seen"),
    );
    if !holds {
        return Ok(format!(
            "{head}It was released with ruling {ruling}, which no longer holds, so its words are \
             not given here. Read `yard read --decisions --ticket {ticket}` and act only on an \
             answer that holds.\n"
        ));
    }
    let text = ruled.map_or_else(String::new, |decision| decision.text);
    Ok(format!(
        "{head}It was released with ruling {ruling}: {text}\n\nThis job answers that park: act on \
         the ruling.\n"
    ))
}

/// `brief` with the decision a role placed the ticket under (`yard ticket
/// place`), for the job of the node it was placed at: that job answers it,
/// with or without an open finding (t-1037).
pub(super) fn answered_placement(
    store: &Store,
    ticket: TicketId,
    node: &str,
    decision: &str,
    brief: String,
) -> Result<String, StoreError> {
    let text = store
        .decisions(ticket)?
        .into_iter()
        .find(|ruled| ruled.name() == decision)
        .map_or_else(String::new, |ruled| ruled.text);
    Ok(format!(
        "{brief}\n\n## The placement this job answers\n\nA role put the ticket at the {node} \
         node under decision {decision}: {text}\n\nThis job answers that decision: act on it.\n"
    ))
}

/// The section a review's order carries for the placements it runs again for:
/// each one's node and decision. A review judges, so it is told what to look
/// at, not to act (t-1773).
pub(super) fn placed_review_section(
    store: &Store,
    ticket: TicketId,
    placements: &[&PlacedReview],
) -> Result<String, StoreError> {
    let decisions = store.decisions(ticket)?;
    let mut section = "\n\n## The placement this review answers\n".to_string();
    for placed in placements {
        let text = decisions
            .iter()
            .find(|ruled| ruled.name() == placed.decision)
            .map_or("", |ruled| ruled.text.as_str());
        section.push_str(&format!(
            "\nA role put the ticket at the {} node under decision {}: {text}\n",
            placed.node, placed.decision
        ));
    }
    section.push_str(
        "\nThis review runs again because of it, on a head it may have passed before. Read the \
         whole change, and look closely at what the decision asks about.\n",
    );
    Ok(section)
}

/// The failure a placed repair is sent back on. It has no job of its own,
/// and `commit` is the head it starts from. On a head with no check result it
/// carries what the ticket's `last` failed check found, if one is on record,
/// and is empty if none is (t-1534). On a head whose check passed it says that
/// no check failed (t-1037).
pub(super) fn placed_repair(
    commit: &CommitSha,
    checked: bool,
    last: Option<&CheckFailed>,
) -> CheckFailed {
    let none = CheckFailed {
        job: JobId(0),
        commit: commit.clone(),
        tests: Vec::new(),
        running: None,
        log: String::new(),
        compared: None,
    };
    match (checked, last) {
        (true, _) => CheckFailed {
            log: "No check failed: a role placed the ticket at the repair node. \
                  Act on the placement's decision in the brief."
                .to_string(),
            ..none
        },
        (false, Some(last)) => CheckFailed {
            tests: last.tests.clone(),
            running: last.running.clone(),
            log: last.log.clone(),
            ..none
        },
        (false, None) => none,
    }
}

/// `brief` with what a placed repair is told of a head with no check result:
/// that it is not checked, and the commit the `last` failed check ran on
/// (t-1534).
pub(super) fn unchecked_head(
    commit: &CommitSha,
    last: Option<&CheckFailed>,
    brief: String,
) -> String {
    let failed = last.map_or_else(
        || {
            "No failed check is on record for this ticket: act on the placement's decision."
                .to_string()
        },
        |last| {
            format!(
                "The failed check given under \"The local check failed\" is the ticket's last \
                 one: it ran on commit {}.",
                last.commit
            )
        },
    );
    format!(
        "{brief}\n\n## This head has not been checked\n\nThe local check has no result on \
         {commit}, the head you start from. {failed}\n"
    )
}
