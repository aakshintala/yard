//! `yard export github` and `yard ticket return` (`docs/design/move.md`,
//! sections 6 and 8): a ticket's record goes back to its issue for the old
//! tools. For each ticket: its saved head pushed to its branch, one comment
//! on its issue with its blockers, park, decisions and notes, and a process
//! label put back. Every ticket is checked before anything is written
//! (D-166-1).

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::time::Duration;

use regex::Regex;
use serde::Serialize;

use crate::config::{Config, ExportState, Repo};
use crate::ports::PortError;
use crate::ports::git::Git;
use crate::ports::github::{CommentWrite, GitHub};
use crate::store::{
    Claim, Hold, Store, StoreError, Ticket, TicketState, WIP_FAILED, WIP_SAVED, is_stop_event,
};
use crate::types::{CommitSha, IssueNumber, TicketId};

#[derive(Debug, thiserror::Error)]
pub enum ExportError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Port(#[from] PortError),
    #[error("{0}")]
    Refused(String),
}

fn refused(text: impl Into<String>) -> ExportError {
    ExportError::Refused(text.into())
}

/// The first line of a ticket's export comment: a later run finds the
/// comment by it and edits it in place (D-166-1, item 4).
pub(crate) fn marker(ticket: TicketId) -> String {
    format!("{MARKER_PREFIX}{ticket} -->")
}

const MARKER_PREFIX: &str = "<!-- yard:export ";

/// Where the decisions start in `body`, when it is a comment an export wrote
/// (the end of it when it holds none). Such a comment holds every decision of its ticket, so an
/// import reads each one from there; it reads one ruling from any other.
pub(crate) fn decisions_from(body: &str) -> Option<usize> {
    if !body.starts_with(MARKER_PREFIX) {
        return None;
    }
    Some(
        body.find(DECISIONS)
            .map_or(body.len(), |at| at + DECISIONS.len()),
    )
}

const DECISIONS: &str = "\n\nDecisions:\n\n";

/// Who holds a ticket's claim while its record goes back: no job can start
/// on it, and yard cannot work it, until the handoff ends (D-166-1, item 5).
const FENCE_HOLDER: &str = "export";
const FENCE_LEASE: Duration = Duration::from_secs(600);

/// Claims on the tickets being sent back, released when it drops.
struct Fence<'a> {
    store: &'a Store,
    held: Vec<Claim>,
}

impl<'a> Fence<'a> {
    fn new(store: &'a Store) -> Fence<'a> {
        Fence {
            store,
            held: Vec::new(),
        }
    }

    /// Claim `ticket`. False when it runs: another holder has its claim, or a
    /// job of it has not ended. A claim of the dispatcher's or a job's that
    /// lands first is seen here, and one that comes later finds this claim.
    fn take(&mut self, ticket: TicketId) -> Result<bool, StoreError> {
        match self
            .store
            .claim_for_close(ticket, FENCE_HOLDER, FENCE_LEASE)
        {
            Ok(claim) => self.held.push(claim),
            Err(StoreError::AlreadyClaimed { .. }) => return Ok(false),
            Err(error) => return Err(error),
        }
        Ok(self.store.unfinished_jobs(ticket)?.is_empty())
    }

    /// The claim this run took on `ticket`.
    fn claim(&self, ticket: TicketId) -> Result<&Claim, ExportError> {
        self.held
            .iter()
            .find(|claim| claim.ticket == ticket)
            .ok_or_else(|| refused(format!("{ticket} is not fenced")))
    }

    /// Call before each git step and each GitHub write: renews the leases and
    /// checks the claim is still this run's (holder and generation). When it
    /// lapsed or another claim replaced it, a job may have started: stop
    /// before any further write.
    fn check(&self, ticket: TicketId) -> Result<(), ExportError> {
        let own = self.claim(ticket)?;
        // Every claim of the run is renewed, so the tickets still waiting for
        // their turn do not lapse while earlier ones are written.
        let mut live = false;
        for claim in &self.held {
            let renewed = self.store.renew_own_claim(claim, FENCE_LEASE)?;
            live |= renewed && claim == own;
        }
        if live {
            return Ok(());
        }
        Err(refused(format!(
            "the claim on {ticket} lapsed or was taken while its record went back: \
             stopped before any further write; run it again"
        )))
    }
}

impl Drop for Fence<'_> {
    fn drop(&mut self) {
        for claim in &self.held {
            // Only this run's own claim, by holder and generation; one that
            // cannot be dropped lapses with its lease.
            let _ = self.store.release_own_claim(claim);
        }
    }
}

/// What goes back for one ticket, decided before anything is written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Outgoing {
    pub(crate) ticket: TicketId,
    pub(crate) issue: IssueNumber,
    pub(crate) state: ExportState,
    /// The process label put back.
    pub(crate) label: String,
    /// The remote branch the saved head goes to.
    pub(crate) branch: String,
    /// The head saved after the ticket's last job; none when no job ran.
    pub(crate) saved: Option<CommitSha>,
    /// The comment's text, below the marker.
    pub(crate) comment: String,
}

/// What was written for one ticket.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Written {
    #[serde(flatten)]
    pub(crate) outgoing: Outgoing,
    /// Whether the saved head was pushed: false when there is none, or the
    /// branch held it already.
    pub(crate) pushed: bool,
    pub(crate) comment_write: CommentWrite,
}

/// What a run wrote.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Report {
    pub(crate) written: Vec<Written>,
    /// Open tickets with no issue: an export cannot write them, so they are
    /// filed by hand (move.md section 8).
    pub(crate) no_issue: Vec<TicketId>,
    pub(crate) text: String,
}

fn settings<'a>(config: &'a Config, repo: &str) -> Result<&'a Repo, ExportError> {
    config
        .repos
        .get(repo)
        .ok_or_else(|| refused(format!("repo {repo} is not in the config")))
}

/// The repo's `ruling_pattern` and `plan_pattern`, compiled.
struct Patterns {
    ruling: Option<Regex>,
    plan: Option<Regex>,
}

fn patterns(repo: &Repo) -> Result<Patterns, ExportError> {
    let compile = |pattern: &Option<String>| {
        pattern
            .as_deref()
            .map(Regex::new)
            .transpose()
            .map_err(|error| refused(error.to_string()))
    };
    Ok(Patterns {
        ruling: compile(&repo.import.ruling_pattern)?,
        plan: compile(&repo.import.plan_pattern)?,
    })
}

/// The ticket's coarse state, never its taker (D-166-1, item 2): parked,
/// else blocked by an open edge or a hold, else ready. The caller holds the
/// ticket's [`Fence`], so it does not run.
pub(crate) fn state_of(store: &Store, ticket: TicketId) -> Result<ExportState, StoreError> {
    Ok(if store.parked(ticket)? {
        ExportState::Parked
    } else if !store.open_blockers(ticket)?.is_empty() || store.is_held(ticket)? {
        ExportState::Blocked
    } else {
        ExportState::Ready
    })
}

/// The process label for `state`: the one the issue carried at import while
/// the state is still what that label mapped to, else the `export` table's.
/// A state with no `export` entry is refused whatever the imported label.
fn label_for(repo: &Repo, ticket: &Ticket, state: ExportState) -> Result<String, String> {
    let Some(table) = repo.export.state.get(&state) else {
        return Err(format!(
            "{} is {}, and [repos.{:?}.export] state has no {} entry",
            ticket.id,
            state.word(),
            ticket.repo,
            state.word()
        ));
    };
    if let Some(label) = &ticket.imported_label
        && repo
            .import
            .state
            .get(label)
            .is_some_and(|mapped| mapped.coarse() == state)
    {
        return Ok(label.clone());
    }
    Ok(table.clone())
}

/// The commit of the ticket's last `wip.saved`, or why it is not the head:
/// the ticket's latest save failed, so its newest work is saved nowhere.
fn saved_head(
    store: &Store,
    ticket: TicketId,
) -> Result<Result<Option<CommitSha>, String>, StoreError> {
    let events = store.events(ticket)?;
    let Some(last) = events
        .iter()
        .rev()
        .find(|event| event.name == WIP_SAVED || event.name == WIP_FAILED)
    else {
        return Ok(Ok(None));
    };
    if last.name == WIP_FAILED {
        let error = last.payload["error"].as_str().unwrap_or("no reason given");
        return Ok(Err(format!(
            "{ticket}: its latest wip save failed ({error}), so its newest work is saved nowhere"
        )));
    }
    Ok(Ok(last.payload["commit"]
        .as_str()
        .map(|commit| CommitSha(commit.to_string()))))
}

/// The comment's text, or why it cannot be written so the old tools read
/// it. The comment as posted (its marker line first) is matched against
/// `ruling_pattern`, which must find each decision under its own id inside
/// that decision's text, and against `plan_pattern`, which must find the
/// plan inside the note's text (D-166-1, item 3).
fn comment(
    store: &Store,
    patterns: &Patterns,
    ticket: &Ticket,
    why: Option<&str>,
) -> Result<Result<String, Vec<String>>, StoreError> {
    let id = ticket.id;
    let mut text = format!(
        "Yard's record of {id}, for the old tools: its blockers, park, decisions and notes."
    );
    if let Some(why) = why {
        text += &format!("\n\nSent back from yard: {why}");
    }
    // Blockers: each edge as "blocked on #N", so the import's reader and the
    // old tools both find it.
    let mut blockers = Vec::new();
    for blocker in store.open_blockers(id)? {
        let blocker = store.ticket(blocker)?;
        blockers.push(match blocker.github_issue {
            Some(issue) if blocker.repo == ticket.repo => format!("- blocked on #{issue}"),
            _ => format!(
                "- blocked on {} ({:?}), a yard ticket with no issue here",
                blocker.id, blocker.title
            ),
        });
    }
    for hold in store.holds(id)? {
        blockers.push(match hold {
            Hold::Issue { issue } => {
                format!("- blocked on #{issue}, held until that issue closes")
            }
            Hold::Date { until } => {
                format!("- held until {}", store.hold_end(until))
            }
            Hold::Sighting => "- held until the next sighting".to_string(),
        });
    }
    for hold in store.external_holds(id)? {
        blockers.push(format!("- waiting on {}, held until cleared", hold.url));
    }
    if !blockers.is_empty() {
        text += &format!("\n\nBlockers:\n{}", blockers.join("\n"));
    }
    if store.parked(id)? {
        let events = store.events(id)?;
        if let Some(park) = events.iter().rev().find(|e| is_stop_event(&e.name)) {
            let reason = park.payload["reason"].as_str().unwrap_or(&park.name);
            // Whoever the park's open topic is addressed to now: a move
            // changes it and leaves the stop event as it was.
            let taker = store
                .parks()?
                .into_iter()
                .find(|park| park.ticket == id)
                .map_or_else(|| "nobody named".to_string(), |park| park.taker);
            let seen = park.payload["seen"].as_str().unwrap_or_default();
            text += &format!("\n\nParked ({reason}) for {taker}:\n{}", seen.trim());
        }
    }
    let mut notes: Vec<String> = store
        .ticket_decision_posts(id)?
        .into_iter()
        .map(|post| format!("By {}:\n{}", post.sender, post.body.trim()))
        .collect();
    notes.reverse();
    if !notes.is_empty() {
        text += &format!("\n\nNotes for the next job:\n\n{}", notes.join("\n\n"));
    }
    let mut plan: Option<Range<usize>> = None;
    if let Some(note) = store.ticket_note(id)? {
        text += &format!(
            "\n\nThe plan, a note and not a decision ({}):\n\n",
            note.url
        );
        let start = text.len();
        text += &note.text;
        plan = Some(start..text.len());
    }
    // Decisions go last: an import reads each from the id to the next one.
    let mut decisions: Vec<(String, Range<usize>)> = Vec::new();
    let mut shown = Vec::new();
    for decision in store.decisions(id)? {
        // A record for its recorder only is left out: the file is for whoever
        // works the ticket.
        if decision.retracted_at.is_some() || store.recorder_only(&decision)? {
            continue;
        }
        let name = decision
            .reference
            .clone()
            .unwrap_or_else(|| decision.name());
        // The id at the start of a line: an imported ruling's text starts
        // with its old id already.
        let block = match decision.text.starts_with(&name) {
            true => decision.text.clone(),
            false => format!("{name} {}", decision.text),
        };
        let kind = serde_json::to_value(decision.kind)
            .ok()
            .and_then(|kind| kind.as_str().map(str::to_string))
            .unwrap_or_default();
        let mut about = vec![format!("{kind} decision")];
        if let Some(by) = &decision.decided_by {
            about.push(format!("by {by}"));
        }
        if let Some(doc) = &decision.doc {
            about.push(format!("doc {doc}"));
        }
        if let Some(url) = &decision.url {
            about.push(format!("from {url}"));
        }
        shown.push((name, block, format!("({})", about.join("; "))));
    }
    if !shown.is_empty() {
        text += DECISIONS;
    }
    for (index, (name, block, about)) in shown.iter().enumerate() {
        if index > 0 {
            text += "\n\n";
        }
        let start = text.len();
        text += block;
        decisions.push((name.clone(), start..text.len()));
        text += &format!("\n{about}");
    }
    // What GitHub holds, and the old tools read: the marker, a blank line,
    // then `text`.
    let offset = marker(id).len() + 2;
    let posted = format!("{}\n\n{text}", marker(id));
    let mut problems = Vec::new();
    for (name, range) in &decisions {
        match &patterns.ruling {
            None => problems.push(format!(
                "{id}: {name} cannot be found by the old tools: the repo has no ruling_pattern"
            )),
            Some(pattern) => {
                let found = pattern
                    .captures_iter(&posted)
                    .filter_map(|found| found.get(1))
                    .any(|found| {
                        found.as_str() == name
                            && found.start() >= range.start + offset
                            && found.start() < range.end + offset
                    });
                if !found {
                    problems.push(format!(
                        "{id}: {name} is not found in the comment as posted by ruling_pattern {:?}",
                        pattern.as_str()
                    ));
                }
            }
        }
    }
    if let Some(range) = &plan {
        match &patterns.plan {
            None => problems.push(format!(
                "{id}: its plan cannot be found by the old tools: the repo has no plan_pattern"
            )),
            Some(pattern) => {
                let found = pattern.find_iter(&posted).any(|found| {
                    found.start() >= range.start + offset && found.start() < range.end + offset
                });
                if !found {
                    problems.push(format!(
                        "{id}: its plan is not found in the comment as posted by plan_pattern {:?}",
                        pattern.as_str()
                    ));
                }
            }
        }
    }
    Ok(match problems.is_empty() {
        true => Ok(text),
        false => Err(problems),
    })
}

/// What goes back for `ticket`, whose state is `state`, or why it cannot.
fn outgoing(
    store: &Store,
    repo: &Repo,
    patterns: &Patterns,
    ticket: &Ticket,
    state: ExportState,
    why: Option<&str>,
) -> Result<Result<Outgoing, Vec<String>>, ExportError> {
    let Some(issue) = ticket.github_issue else {
        return Err(refused(format!("{} has no issue", ticket.id)));
    };
    let label = label_for(repo, ticket, state);
    let comment = comment(store, patterns, ticket, why)?;
    let saved = saved_head(store, ticket.id)?;
    Ok(match (label, comment, saved) {
        (Ok(label), Ok(comment), Ok(saved)) => Ok(Outgoing {
            ticket: ticket.id,
            issue,
            state,
            label,
            branch: ticket
                .branch
                .clone()
                .unwrap_or_else(|| format!("yard/{}", ticket.id)),
            saved,
            comment,
        }),
        (label, comment, saved) => Err(label
            .err()
            .into_iter()
            .chain(comment.err().into_iter().flatten())
            .chain(saved.err())
            .collect()),
    })
}

/// Every process label the repo knows: the import map's and the export
/// table's.
fn process_labels(repo: &Repo) -> BTreeSet<&str> {
    repo.import
        .state
        .keys()
        .chain(repo.export.state.values())
        .map(String::as_str)
        .collect()
}

/// Write one ticket: the saved head to its branch, the comment, then the
/// process label, taking off any other the issue carries. `labels` are the
/// issue's labels now, or `None` when unknown: then each other process
/// label is taken off whether there or not.
fn write(
    fence: &Fence,
    git: &dyn Git,
    github: &dyn GitHub,
    repo_name: &str,
    repo: &Repo,
    out: Outgoing,
    labels: Option<&[String]>,
) -> Result<Written, ExportError> {
    let pushed = match &out.saved {
        Some(saved) => {
            fence.check(out.ticket)?;
            git.push_saved(repo_name, out.ticket, saved, &out.branch)?
        }
        None => false,
    };
    fence.check(out.ticket)?;
    let comment_write =
        github.upsert_comment(repo_name, out.issue, &marker(out.ticket), &out.comment)?;
    let carries = |label: &str| labels.is_none_or(|labels| labels.iter().any(|l| l == label));
    for label in process_labels(repo) {
        if label != out.label && carries(label) {
            fence.check(out.ticket)?;
            github.remove_label(repo_name, out.issue, label)?;
        }
    }
    if labels.is_none_or(|labels| !labels.contains(&out.label)) {
        fence.check(out.ticket)?;
        github.add_label(repo_name, out.issue, &out.label)?;
    }
    Ok(Written {
        outgoing: out,
        pushed,
        comment_write,
    })
}

/// The labels of each open issue of the repo, read once.
fn open_labels(
    github: &dyn GitHub,
    repo: &str,
) -> Result<BTreeMap<IssueNumber, Vec<String>>, ExportError> {
    Ok(github
        .open_issues(repo)?
        .into_iter()
        .map(|issue| (issue.number, issue.labels))
        .collect())
}

fn line(written: &Written) -> String {
    let out = &written.outgoing;
    let pushed = match (&out.saved, written.pushed) {
        (Some(saved), true) => format!("pushed {saved} to {}", out.branch),
        (Some(saved), false) => format!("{} holds {saved} already", out.branch),
        (None, _) => "no saved head".to_string(),
    };
    let comment = match written.comment_write {
        CommentWrite::Posted => "comment posted",
        CommentWrite::Edited => "comment edited",
        CommentWrite::Unchanged => "comment unchanged",
    };
    format!(
        "{} #{}: {}, label {}; {pushed}; {comment}",
        out.ticket,
        out.issue,
        out.state.word(),
        out.label
    )
}

/// `yard export github <repo>`: every open ticket of the repo back to its
/// issue. Refuses, writing nothing, while any ticket runs or any cannot be
/// written as the old tools read it, naming each.
pub(crate) fn github(
    store: &Store,
    config: &Config,
    git: &dyn Git,
    github: &dyn GitHub,
    repo_name: &str,
) -> Result<Report, ExportError> {
    let repo = settings(config, repo_name)?;
    let patterns = patterns(repo)?;
    let tickets: Vec<Ticket> = store
        .list_tickets()?
        .into_iter()
        .filter(|ticket| ticket.repo == repo_name && ticket.state == TicketState::Open)
        .collect();
    let mut problems = Vec::new();
    let mut todo = Vec::new();
    let mut no_issue = Vec::new();
    // Every ticket is fenced from here to the last write: nothing starts on
    // one while the export checks and writes.
    let mut fence = Fence::new(store);
    for ticket in &tickets {
        if !fence.take(ticket.id)? {
            problems.push(format!("{} is running: let it end or cancel it", ticket.id));
            continue;
        }
        let state = state_of(store, ticket.id)?;
        if ticket.github_issue.is_none() {
            no_issue.push(ticket.id);
            continue;
        }
        match outgoing(store, repo, &patterns, ticket, state, None)? {
            Ok(out) => {
                if let Some(saved) = &out.saved
                    && let Err(error) = git.check_saved(repo_name, out.ticket, saved, &out.branch)
                {
                    problems.push(error.to_string());
                }
                todo.push(out);
            }
            Err(found) => problems.extend(found),
        }
    }
    if !problems.is_empty() {
        return Err(refused(format!(
            "the export of {repo_name} is refused, and nothing was written:\n{}",
            problems.join("\n")
        )));
    }
    let labels = open_labels(github, repo_name)?;
    let mut written = Vec::new();
    for out in todo {
        let carried = labels.get(&out.issue).map(Vec::as_slice);
        written.push(write(&fence, git, github, repo_name, repo, out, carried)?);
    }
    let mut text: String = written.iter().map(|w| line(w) + "\n").collect();
    for ticket in &no_issue {
        text += &format!("{ticket}: no issue; file it by hand\n");
    }
    text += &format!("exported {} ticket(s) of {repo_name}\n", written.len());
    Ok(Report {
        written,
        no_issue,
        text,
    })
}

/// `yard ticket return <ticket> --why <text>`: what an export does for one
/// ticket, then the trial label off its issue and the ticket closed with
/// reason `returned` (D-166-1, item 1). Refused on a closed or running
/// ticket and on one with no issue.
pub(crate) fn return_ticket(
    store: &Store,
    config: &Config,
    git: &dyn Git,
    github: &dyn GitHub,
    id: TicketId,
    why: &str,
    by: &str,
) -> Result<Report, ExportError> {
    let ticket = store.ticket(id)?;
    if ticket.state == TicketState::Closed {
        return Err(refused(format!("{id} is closed")));
    }
    if ticket.internal || ticket.github_issue.is_none() {
        return Err(refused(format!(
            "{id} has no issue: the old tools would never see it; file one by hand"
        )));
    }
    let repo = settings(config, &ticket.repo)?;
    let patterns = patterns(repo)?;
    let mut fence = Fence::new(store);
    if !fence.take(id)? {
        return Err(refused(format!(
            "{id} is running: let it end or cancel it first"
        )));
    }
    let state = state_of(store, id)?;
    let out = match outgoing(store, repo, &patterns, &ticket, state, Some(why))? {
        Ok(out) => out,
        Err(problems) => {
            return Err(refused(format!(
                "the return of {id} is refused, and nothing was written:\n{}",
                problems.join("\n")
            )));
        }
    };
    if let Some(saved) = &out.saved {
        git.check_saved(&ticket.repo, id, saved, &out.branch)?;
    }
    let issue = out.issue;
    let labels = open_labels(github, &ticket.repo)?;
    let carried = labels.get(&issue).map(Vec::as_slice);
    let written = write(&fence, git, github, &ticket.repo, repo, out, carried)?;
    // The close checks the claim once more, in its own transaction, and drops
    // only that claim. Closed in yard before the trial label comes off: a stop between the
    // two leaves the issue held back from both, never open to both.
    store.close_returned(id, fence.claim(id)?, by, why, &written.outgoing.label)?;
    // Unset, there is no trial label to take off (D-166-1, item 5).
    if let Some(label) = &repo.only_label
        && carried.is_none_or(|labels| labels.contains(label))
        && let Err(error) = github.remove_label(&ticket.repo, issue, label)
    {
        return Err(refused(format!(
            "{id} is closed and returned, but label {label} is still on #{issue}: \
             take it off by hand ({error})"
        )));
    }
    let text = format!("{}\n{id} closed, returned\n", line(&written));
    Ok(Report {
        written: vec![written],
        no_issue: Vec::new(),
        text,
    })
}

#[cfg(test)]
mod tests;
