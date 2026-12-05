//! `yard export github` and `yard ticket return` (`docs/design/move.md`,
//! sections 6 and 8): a ticket's record goes back to its issue for the old
//! tools. For each ticket: its saved head pushed to its branch, one comment
//! on its issue with its blockers, park, decisions and notes, and a process
//! label put back. Every ticket is checked before anything is written
//! (D-166-1).

use std::collections::{BTreeMap, BTreeSet};

use regex::Regex;
use serde::Serialize;

use crate::config::{Config, ExportState, Repo};
use crate::ports::PortError;
use crate::ports::git::Git;
use crate::ports::github::{CommentWrite, GitHub};
use crate::store::{Hold, Store, StoreError, Ticket, TicketState, WIP_SAVED, is_stop_event};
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
pub fn marker(ticket: TicketId) -> String {
    format!("<!-- yard:export {ticket} -->")
}

/// What goes back for one ticket, decided before anything is written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Outgoing {
    pub ticket: TicketId,
    pub issue: IssueNumber,
    pub state: ExportState,
    /// The process label put back.
    pub label: String,
    /// The remote branch the saved head goes to.
    pub branch: String,
    /// The head saved after the ticket's last job; none when no job ran.
    pub saved: Option<CommitSha>,
    /// The comment's text, below the marker.
    pub comment: String,
}

/// What was written for one ticket.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Written {
    #[serde(flatten)]
    pub outgoing: Outgoing,
    /// Whether the saved head was pushed: false when there is none, or the
    /// branch held it already.
    pub pushed: bool,
    pub comment_write: CommentWrite,
}

/// What a run wrote.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Report {
    pub written: Vec<Written>,
    /// Open tickets with no issue: an export cannot write them, so they are
    /// filed by hand (move.md section 8).
    pub no_issue: Vec<TicketId>,
    pub text: String,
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
/// else blocked by an open edge or a hold, else ready. `None` while it runs:
/// a live claim or a job not ended.
pub fn state_of(store: &Store, ticket: TicketId) -> Result<Option<ExportState>, StoreError> {
    if store.is_claimed(ticket)? || !store.unfinished_jobs(ticket)?.is_empty() {
        return Ok(None);
    }
    Ok(Some(if store.parked(ticket)? {
        ExportState::Parked
    } else if !store.open_blockers(ticket)?.is_empty() || store.is_held(ticket)? {
        ExportState::Blocked
    } else {
        ExportState::Ready
    }))
}

/// The process label for `state`: the one the issue carried at import while
/// the state is still what that label mapped to, else the `export` table's.
fn label_for(repo: &Repo, ticket: &Ticket, state: ExportState) -> Result<String, String> {
    if let Some(label) = &ticket.imported_label
        && repo
            .import
            .state
            .get(label)
            .is_some_and(|mapped| mapped.coarse() == state)
    {
        return Ok(label.clone());
    }
    repo.export.state.get(&state).cloned().ok_or_else(|| {
        format!(
            "{} is {}, and [repos.{:?}.export] state has no {} entry",
            ticket.id,
            state.word(),
            ticket.repo,
            state.word()
        )
    })
}

/// The commit of the ticket's last `wip.saved`.
fn saved_head(store: &Store, ticket: TicketId) -> Result<Option<CommitSha>, StoreError> {
    Ok(store
        .events(ticket)?
        .iter()
        .rev()
        .find(|event| event.name == WIP_SAVED)
        .and_then(|event| event.payload["commit"].as_str())
        .map(|commit| CommitSha(commit.to_string())))
}

/// The comment's text, or why it cannot be written so the old tools read
/// it: a decision `ruling_pattern` does not find under its own id, or a
/// note `plan_pattern` does not find (D-166-1, item 3).
fn comment(
    store: &Store,
    patterns: &Patterns,
    ticket: &Ticket,
    why: Option<&str>,
) -> Result<Result<String, Vec<String>>, StoreError> {
    let id = ticket.id;
    let mut problems = Vec::new();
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
                format!("- held until {}", &crate::store::format_at(until)[..10])
            }
            Hold::Sighting => "- held until the next sighting".to_string(),
        });
    }
    if !blockers.is_empty() {
        text += &format!("\n\nBlockers:\n{}", blockers.join("\n"));
    }
    if store.parked(id)? {
        let events = store.events(id)?;
        if let Some(park) = events.iter().rev().find(|e| is_stop_event(&e.name)) {
            let reason = park.payload["reason"].as_str().unwrap_or(&park.name);
            let taker = park.payload["for"].as_str().unwrap_or("nobody named");
            let seen = park.payload["seen"].as_str().unwrap_or_default();
            text += &format!("\n\nParked ({reason}) for {taker}:\n{}", seen.trim());
        }
    }
    let mut decisions = Vec::new();
    for decision in store.decisions(id)? {
        if decision.retracted_at.is_some() {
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
        match &patterns.ruling {
            None => problems.push(format!(
                "{id}: {name} cannot be found by the old tools: the repo has no ruling_pattern"
            )),
            Some(pattern) => {
                let found = pattern
                    .captures(&block)
                    .and_then(|found| found.get(1))
                    .map(|found| found.as_str());
                if found != Some(name.as_str()) {
                    problems.push(format!(
                        "{id}: {name}, written as {:?}, does not match ruling_pattern {:?}",
                        block.lines().next().unwrap_or_default(),
                        pattern.as_str()
                    ));
                }
            }
        }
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
        decisions.push(format!("{block}\n({})", about.join("; ")));
    }
    if !decisions.is_empty() {
        text += &format!("\n\nDecisions:\n\n{}", decisions.join("\n\n"));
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
    if let Some(note) = store.ticket_note(id)? {
        match &patterns.plan {
            None => problems.push(format!(
                "{id}: its plan cannot be found by the old tools: the repo has no plan_pattern"
            )),
            Some(pattern) if !pattern.is_match(&note.text) => problems.push(format!(
                "{id}: its plan does not match plan_pattern {:?}",
                pattern.as_str()
            )),
            Some(_) => {}
        }
        text += &format!(
            "\n\nThe plan, a note and not a decision ({}):\n\n{}",
            note.url, note.text
        );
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
    Ok(match (label, comment) {
        (Ok(label), Ok(comment)) => Ok(Outgoing {
            ticket: ticket.id,
            issue,
            state,
            label,
            branch: ticket
                .branch
                .clone()
                .unwrap_or_else(|| format!("yard/{}", ticket.id)),
            saved: saved_head(store, ticket.id)?,
            comment,
        }),
        (label, comment) => Err(label
            .err()
            .into_iter()
            .chain(comment.err().into_iter().flatten())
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
    git: &dyn Git,
    github: &dyn GitHub,
    repo_name: &str,
    repo: &Repo,
    out: Outgoing,
    labels: Option<&[String]>,
) -> Result<Written, ExportError> {
    let pushed = match &out.saved {
        Some(saved) => git.push_saved(repo_name, out.ticket, saved, &out.branch)?,
        None => false,
    };
    let comment_write =
        github.upsert_comment(repo_name, out.issue, &marker(out.ticket), &out.comment)?;
    let carries = |label: &str| labels.is_none_or(|labels| labels.iter().any(|l| l == label));
    for label in process_labels(repo) {
        if label != out.label && carries(label) {
            github.remove_label(repo_name, out.issue, label)?;
        }
    }
    if labels.is_none_or(|labels| !labels.contains(&out.label)) {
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
pub fn github(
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
    for ticket in &tickets {
        let Some(state) = state_of(store, ticket.id)? else {
            problems.push(format!("{} is running: let it end or cancel it", ticket.id));
            continue;
        };
        if ticket.github_issue.is_none() {
            no_issue.push(ticket.id);
            continue;
        }
        match outgoing(store, repo, &patterns, ticket, state, None)? {
            Ok(out) => todo.push(out),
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
        written.push(write(git, github, repo_name, repo, out, carried)?);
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
pub fn return_ticket(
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
    let Some(state) = state_of(store, id)? else {
        return Err(refused(format!(
            "{id} is running: let it end or cancel it first"
        )));
    };
    let out = match outgoing(store, repo, &patterns, &ticket, state, Some(why))? {
        Ok(out) => out,
        Err(problems) => {
            return Err(refused(format!(
                "the return of {id} is refused, and nothing was written:\n{}",
                problems.join("\n")
            )));
        }
    };
    let issue = out.issue;
    let labels = open_labels(github, &ticket.repo)?;
    let carried = labels.get(&issue).map(Vec::as_slice);
    let written = write(git, github, &ticket.repo, repo, out, carried)?;
    // Unset, there is no trial label to take off (D-166-1, item 5).
    if let Some(label) = &repo.only_label
        && carried.is_none_or(|labels| labels.contains(label))
    {
        github.remove_label(&ticket.repo, issue, label)?;
    }
    store.close_returned(id, by, why, &written.outgoing.label)?;
    let text = format!("{}\n{id} closed, returned\n", line(&written));
    Ok(Report {
        written: vec![written],
        no_issue: Vec::new(),
        text,
    })
}

#[cfg(test)]
mod tests;
