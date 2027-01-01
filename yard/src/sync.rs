//! Issues in, tickets out (`docs/design/move.md`, section 5). [`poll`]
//! reads a repo's issues changed since its cursor: a new issue becomes a
//! ticket parked `imported` for the triage role, comments go to the archive
//! and outside ones to a topic, a sighting ends a `sighting` hold, and an
//! edit on GitHub is taken in before triage and written over after it.
//! [`publish`] writes yard's side to GitHub: an issue for a ticket made in
//! yard, and any change to a published ticket's title, body, carried labels
//! or milestone.
//!
//! What yard last wrote is kept per ticket ([`Published`]), so a difference
//! on GitHub is told from one in yard. Text goes to GitHub through the
//! redactor, so GitHub's text is compared with `clean` of what yard keeps.

use std::collections::BTreeSet;

use crate::conductor::Event;
use crate::config::{Config, Repo};
use crate::import::{archive_rows, carried, polled_ticket};
use crate::ports::PortError;
use crate::ports::github::{
    GitHub, Issue, IssueClose, IssueComment, IssueState, IssueWrite, NewIssue, PolledIssue,
};
use crate::store::{
    ArchiveRow, Hold, IssueImport, IssueMark, NewPost, PostKind, Published, Store, StoreError,
    Ticket, TicketEdit, TicketState, YARDD, github_time, outside_comments_headline,
    replaced_text_headline,
};
use crate::types::{IssueNumber, TicketId, Timestamp};

#[derive(Debug, thiserror::Error)]
pub(crate) enum SyncError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Port(#[from] PortError),
}

impl From<SyncError> for crate::conductor::ConductorError {
    fn from(error: SyncError) -> Self {
        match error {
            SyncError::Store(error) => error.into(),
            SyncError::Port(error) => error.into(),
        }
    }
}

/// What one poll did, for its tests and its log.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Polled {
    /// Tickets made from new issues.
    pub(crate) made: Vec<TicketId>,
    /// Topics opened with outside comments.
    pub(crate) topics: Vec<i64>,
    /// Tickets asked to close `quiet`.
    pub(crate) quiet: Vec<TicketId>,
}

/// Text as it reads once it has gone through the redactor; an error when it
/// could not be cleaned, which stops the sync before it writes.
pub(crate) type Clean<'a> = &'a dyn Fn(&str) -> Result<String, PortError>;

/// Read `repo`'s issues changed since the last poll and bring each into
/// the store; then end every `issue` hold of `repo` whose issue closed.
///
/// `go_on` is asked before each issue: once it answers no, as when launching
/// is paused, the poll stops there with its place saved, and the next one
/// goes on from it.
pub(crate) fn poll(
    store: &Store,
    config: &Config,
    github: &dyn GitHub,
    repo: &str,
    clean: Clean<'_>,
    go_on: &dyn Fn() -> bool,
) -> Result<Polled, SyncError> {
    let mut polled = Polled::default();
    if !go_on() {
        return Ok(polled);
    }
    let Some(settings) = config.repos.get(repo) else {
        return Ok(polled);
    };
    let triage = config.repo_triage(repo);
    let label = settings.only_label.as_deref();
    let import = store.poll_import(repo, label)?;
    // After an import the poll goes on from the place saved before it, under
    // whatever `only_label`. With none, the import's start will do unless an
    // issue already had a ticket then (move.md section 5).
    let since = match &import {
        None => store.poll_since(repo, label)?,
        Some(import) => store
            .poll_place(repo)?
            .or_else(|| (!import.had_tickets).then(|| github_time(import.began))),
    };
    // A listing is not a snapshot: a change after it starts can move into a
    // page already read, or make a previously returned issue stale. Revisit
    // that interval on the next poll rather than advancing past it.
    let listing_began = github_time(store.now());
    let mut issues = github.issues_since(repo, since.as_deref())?;
    issues.sort_by(|a, b| a.updated_at.cmp(&b.updated_at));
    let mut cursor = since;
    for listed in &issues {
        if !go_on() {
            return Ok(polled);
        }
        let passed = match &import {
            Some(import) => imported_already(store, repo, import, listed)?,
            None => false,
        };
        if !passed {
            poll_issue(
                store,
                settings,
                triage,
                github,
                repo,
                listed,
                clean,
                &mut polled,
            )?;
        }
        let safe_at = listed.updated_at.as_str().min(listing_began.as_str());
        if cursor.as_deref().is_none_or(|at| safe_at > at) {
            cursor = Some(safe_at.to_string());
        }
        // The place is kept as each issue is done, so a poll that stops
        // goes on from here. A failed issue returns above it.
        if let Some(cursor) = &cursor {
            store.set_poll_since(repo, cursor, label)?;
        }
    }
    // The place is saved under this `only_label` even when nothing was
    // listed, before the import is forgotten.
    if let Some(cursor) = cursor {
        store.set_poll_since(repo, &cursor, label)?;
    }
    let redacted = match &import {
        Some(import) => redact_imported(store, settings, github, repo, import, clean, go_on)
            .and_then(|done| {
                if done {
                    store.end_import(repo, import)?;
                }
                Ok(())
            }),
        None => Ok(()),
    };
    if !go_on() {
        redacted?;
        return Ok(polled);
    }
    store.end_issue_holds(|named, issue| -> Result<bool, SyncError> {
        if named != repo {
            return Ok(false);
        }
        Ok(github.issue_state(repo, issue)? == IssueState::Closed)
    })?;
    polled.quiet = quiet_close(store, settings, github, repo)?;
    redacted?;
    Ok(polled)
}

/// Write the redacted title and body to each issue of `import` that still
/// reads as the import took it, where redaction changes that text (move.md,
/// section 5). The listing leaves out an issue nobody touched, so this reads
/// the tickets instead. An edited issue is left to the poll and publish.
///
/// `false` when `go_on` stopped it. An issue that fails leaves the others to
/// be done, and its error is returned after them. A rate limit ends the pass
/// at once. Either way the import stays for the next poll.
fn redact_imported(
    store: &Store,
    settings: &Repo,
    github: &dyn GitHub,
    repo: &str,
    import: &IssueImport,
    clean: Clean<'_>,
    go_on: &dyn Fn() -> bool,
) -> Result<bool, SyncError> {
    let mut failed = None;
    for ticket in store.public_issue_tickets_since(repo, import.began)? {
        if !go_on() {
            return Ok(false);
        }
        match redact_issue(store, settings, github, repo, &ticket, clean) {
            Ok(()) => {}
            Err(error @ SyncError::Port(PortError::RateLimited { .. })) => return Err(error),
            Err(error) => failed = failed.or(Some(error)),
        }
    }
    failed.map_or(Ok(true), Err)
}

/// [`redact_imported`] for one ticket's issue.
fn redact_issue(
    store: &Store,
    settings: &Repo,
    github: &dyn GitHub,
    repo: &str,
    ticket: &Ticket,
    clean: Clean<'_>,
) -> Result<(), SyncError> {
    let Some(issue) = ticket.github_issue else {
        return Ok(());
    };
    if returned(store, ticket.id)? {
        return Ok(());
    }
    let Some(before) = store.published(ticket.id)? else {
        return Ok(());
    };
    let (title, body) = (clean(&before.title)?, clean(&before.body)?);
    if title == before.title && body == before.body {
        return Ok(());
    }
    let remote = github.polled_issue(repo, issue)?;
    if skipped(settings, &remote.issue.labels) {
        return Ok(());
    }
    let remote = unmarked(github, repo, &remote)?.0.issue;
    if !fenced(settings, &remote.labels) {
        return Ok(());
    }
    let write = IssueWrite {
        title: (remote.title == before.title && title != before.title).then_some(title),
        body: (remote.body == before.body && body != before.body).then_some(body),
        ..IssueWrite::default()
    };
    if !write.is_empty() {
        github.write_issue(repo, issue, &write)?;
    }
    Ok(())
}

/// The import already has all of `listed`: it was last updated before the
/// import began, and no ticket older than that waits for what changed on it.
fn imported_already(
    store: &Store,
    repo: &str,
    import: &IssueImport,
    listed: &PolledIssue,
) -> Result<bool, SyncError> {
    if listed.updated_at >= github_time(import.began) {
        return Ok(false);
    }
    Ok(match store.ticket_for_issue(repo, listed.issue.number)? {
        Some(id) => store.ticket(id)?.created_at >= import.began,
        None => true,
    })
}

/// Bring one listed issue into the store: archived, made a ticket, or its
/// ticket brought up to date.
#[allow(clippy::too_many_arguments)]
fn poll_issue(
    store: &Store,
    settings: &Repo,
    triage: &str,
    github: &dyn GitHub,
    repo: &str,
    listed: &PolledIssue,
    clean: Clean<'_>,
    polled: &mut Polled,
) -> Result<(), SyncError> {
    if skipped(settings, &listed.issue.labels) {
        return Ok(());
    }
    let (found, filing) = unmarked(github, repo, listed)?;
    let found = &found;
    let issue = &found.issue;
    // Outside the fence an issue is not yard's, whether or not it has a
    // ticket.
    if !fenced(settings, &issue.labels) {
        return Ok(());
    }
    let id = match store.ticket_for_issue(repo, issue.number)? {
        Some(id) => id,
        None => match filed_here(store, settings, github, repo, issue, filing.as_deref())? {
            Some(id) => id,
            None if found.state == IssueState::Closed => {
                let comments = github.issue_comments(repo, issue.number)?;
                store.archive(&archive_rows(repo, issue, true, &comments))?;
                return Ok(());
            }
            None => {
                let imported = polled_ticket(settings, repo, triage, issue);
                let Some(ticket) = store.import_ticket(&imported, triage)? else {
                    return Ok(());
                };
                polled.made.push(ticket.id);
                ticket.id
            }
        },
    };
    if let Some(topic) = ticketed(store, settings, triage, github, repo, id, found, clean)? {
        polled.topics.push(topic);
    }
    Ok(())
}

/// Ask for a `quiet` close of each open ticket of `repo` whose `sighting`
/// hold has lasted the repo's `quiet_close` days and base-branch runs
/// (`docs/design/move.md`, section 4a). The clock starts when the hold was
/// set: a sighting ends the hold, so none on the issue is newer while it
/// stands. GitHub is asked for the runs only for a ticket whose days are
/// met, at most once a day a ticket; when an ask fails nothing closes on
/// this pass. A ticket with a close already asked for, and one whose issue
/// is outside the fence or skipped, is left alone.
pub(crate) fn quiet_close(
    store: &Store,
    settings: &Repo,
    github: &dyn GitHub,
    repo: &str,
) -> Result<Vec<TicketId>, SyncError> {
    const DAY_MS: i64 = 24 * 60 * 60 * 1_000;
    let Some(rule) = settings.quiet_close else {
        return Ok(Vec::new());
    };
    let now = store.now();
    let pending = store.close_requested()?;
    let mut due = Vec::new();
    for held in store.sighting_held(repo)? {
        if now.0.saturating_sub(held.since.0).div_euclid(DAY_MS) < i64::from(rule.days) {
            continue;
        }
        // A close already asked for runs as asked.
        if pending.contains(&held.ticket) {
            continue;
        }
        // An issue the poll leaves alone, outside the fence or skipped, is
        // not yard's to close.
        let ticket = store.ticket(held.ticket)?;
        if let Some(issue) = ticket.github_issue.filter(|_| !ticket.internal) {
            let labels = github.issue_labels(repo, issue)?;
            if skipped(settings, &labels) || !fenced(settings, &labels) {
                continue;
            }
        }
        if rule.base_runs > 0 {
            if held
                .runs_asked_at
                .is_some_and(|at| now.0.saturating_sub(at.0) < DAY_MS)
            {
                continue;
            }
            store.runs_asked(held.ticket)?;
            if github.base_runs_since(repo, held.since)? < rule.base_runs {
                continue;
            }
        }
        due.push((held.ticket, held.since));
    }
    let mut closed = Vec::new();
    for (ticket, since) in due {
        // Only the hold judged is closed on: one set again meanwhile starts
        // its clock over.
        if store.close_quiet(ticket, since)? {
            closed.push(ticket);
        }
    }
    Ok(closed)
}

/// Bring one issue that has a ticket into the store, and put yard's side
/// back on the issue. Returns the topic opened with outside comments.
#[allow(clippy::too_many_arguments)]
fn ticketed(
    store: &Store,
    settings: &Repo,
    triage: &str,
    github: &dyn GitHub,
    repo: &str,
    id: TicketId,
    found: &PolledIssue,
    clean: Clean<'_>,
) -> Result<Option<i64>, SyncError> {
    let issue = &found.issue;
    let comments = github.issue_comments(repo, issue.number)?;
    // The comments, the end of a sighting hold and the topic are written
    // together: a stop between them would leave the comments seen and the
    // other two never done.
    let topic = store.atomically(|| -> Result<Option<i64>, SyncError> {
        let sighted = |comment: &&IssueComment, after: Timestamp, or_at: bool| {
            settings.sighting_logins.contains(&comment.author)
                && match or_at {
                    true => comment.created_at >= after,
                    false => comment.created_at > after,
                }
        };
        let added: BTreeSet<String> = store
            .archive_new(&archive_rows(repo, issue, false, &comments))?
            .into_iter()
            .map(|row| row.url)
            .collect();
        let new: Vec<&IssueComment> = comments
            .iter()
            .filter(|comment| added.contains(&comment.url))
            .collect();
        // A sighting ends the hold only when it was posted after the hold
        // was set: one posted before is old news the poll reached late.
        if let Some(set) = store.sighting_set_at(id)?
            && new.iter().any(|comment| sighted(comment, set, true))
        {
            store.clear_hold(id, Some(&Hold::Sighting))?;
        }
        // A sighting after a `quiet` close was asked for opens the ticket
        // again, its record intact (move.md, section 4a); no other close
        // does. It counts even when the poll saw it before the close
        // finished: the close then stands, and this opens the ticket once
        // it has.
        if let Some(closed) = store.quiet_closed_at(id)?
            && comments
                .iter()
                .any(|comment| sighted(&comment, closed, false))
        {
            store.reopen_quiet(id, YARDD)?;
        }
        if found.state == IssueState::Open {
            for comment in &new {
                if settings.sighting_logins.contains(&comment.author)
                    && store.reopen_merged_sighting(id, comment.created_at)?
                {
                    break;
                }
            }
        }
        outside_topic(store, settings, triage, &store.ticket(id)?, issue, &new)
    })?;
    let mut ticket = store.ticket(id)?;
    // An internal ticket is never published, whatever issue number it holds.
    if ticket.internal {
        return Ok(topic);
    }
    let mut state = found.state;
    // The issue of a reopened ticket opens with it. Recorded once done, so
    // a failed write is tried again on the next poll.
    if ticket.state == TicketState::Open && store.issue_reopen_owed(id)? {
        if state == IssueState::Closed {
            github.reopen_issue(repo, issue.number)?;
        }
        let reopened = serde_json::json!({ "issue": issue.number });
        store.append_event(id, crate::store::ISSUE_REOPENED, &reopened)?;
        state = IssueState::Open;
    }
    let closed = ticket.state == TicketState::Closed;
    if closed {
        // Reopened on GitHub: the ticket stays closed, so the issue does.
        if state == IssueState::Open && closed_issue(store, id)? {
            github.close_issue(repo, issue.number, close_how(store, id)?)?;
        }
        // A ticket sent back to the old tools has left yard's hands.
        if returned(store, id)? {
            return Ok(topic);
        }
    }
    let before = store.published(id)?.unwrap_or_else(|| published(&ticket));
    let title_edited = edited(&issue.title, &before.title, clean)?;
    let body_edited = edited(&issue.body, &before.body, clean)?;
    let edited = title_edited || body_edited;
    if edited && !closed && store.is_untriaged(id)? {
        // Only the field that changed on GitHub is taken: the other keeps
        // what yard has.
        let title =
            Some(issue.title.as_str()).filter(|title| title_edited && *title != ticket.title);
        let body = Some(issue.body.as_str()).filter(|body| body_edited && *body != ticket.body);
        if title.is_some() || body.is_some() {
            let by = format!("github:{}", issue.author);
            // The API does not say who edited, so the text is outside text
            // even when the issue's author is on the team.
            store.mark_outside(id)?;
            ticket = store
                .edit_ticket(
                    id,
                    &TicketEdit {
                        at: Some(ticket.revision),
                        title,
                        body,
                        by: &by,
                        running: true,
                    },
                )?
                .0;
        }
    } else if edited {
        keep_replaced(store, triage, repo, id, issue, &found.updated_at)?;
    }
    write_back(github, settings, repo, issue, &ticket, clean)?;
    store.set_published(id, &published(&ticket))?;
    // The text is dealt with first: an edit made before the close is taken
    // in or kept, and the poll's cursor moves past it.
    if !closed && state == IssueState::Closed {
        close_from_github(store, id, found)?;
    }
    Ok(topic)
}

/// Whether an issue with `labels` carries one of the repo's `skip_labels`:
/// yard never pulls it, archives it or writes to it.
fn skipped(settings: &Repo, labels: &[String]) -> bool {
    labels
        .iter()
        .any(|label| settings.import.skip_labels.contains(label))
}

/// Whether the issue is inside the repo's fence: it carries `only_label`,
/// or the repo sets none.
fn fenced(settings: &Repo, labels: &[String]) -> bool {
    settings
        .only_label
        .as_ref()
        .is_none_or(|label| labels.contains(label))
}

/// An issue yard filed for a ticket of its own, whose number it did not
/// record before it stopped: the issue carries the filing word of a ticket
/// that wants an issue (`filing` is set only for an issue by yard's own
/// login, see [`unmarked`]). Links them, so the issue is not a new ticket
/// and the ticket is not given a second issue. Neither text nor the word
/// alone links: the word is public, so anyone can copy it into an issue;
/// only yard's own login filed the real one.
fn filed_here(
    store: &Store,
    settings: &Repo,
    github: &dyn GitHub,
    repo: &str,
    issue: &Issue,
    filing: Option<&str>,
) -> Result<Option<TicketId>, SyncError> {
    let Some(id) = filing
        .map(|word| store.wanted_by_filing(repo, word))
        .transpose()?
        .flatten()
    else {
        return Ok(None);
    };
    link_filed(
        store,
        settings,
        github,
        repo,
        id,
        issue.number,
        &held(issue),
    )?;
    Ok(Some(id))
}

/// Record `issue` as the one filed for `id`, with `written` as the text it
/// was filed with. A ticket closed before its
/// issue was filed has the issue closed first: if that fails nothing is
/// linked, and the next sync finds the issue by its word and closes it.
fn link_filed(
    store: &Store,
    settings: &Repo,
    github: &dyn GitHub,
    repo: &str,
    id: TicketId,
    issue: IssueNumber,
    written: &Published,
) -> Result<(), SyncError> {
    close_filed(store, settings, github, repo, &store.ticket(id)?, issue)?;
    store.set_issue(id, issue, written)?;
    Ok(())
}

/// The line yard ends an issue's body with when it files the issue: an HTML
/// comment, so GitHub does not show it, with the ticket's filing word.
const MARK: &str = "<!-- yard-filing:";

fn mark(body: &str, word: &str) -> String {
    match body.is_empty() {
        true => format!("{MARK}{word} -->"),
        false => format!("{body}\n\n{MARK}{word} -->"),
    }
}

/// `body` without the line [`mark`] added, and the word in it.
fn split_mark(body: &str) -> (&str, Option<&str>) {
    let Some(at) = body.rfind(MARK) else {
        return (body, None);
    };
    let Some(word) = body[at + MARK.len()..].strip_suffix(" -->") else {
        return (body, None);
    };
    if word.is_empty() || !word.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return (body, None);
    }
    let head = &body[..at];
    let head = head
        .strip_suffix("\n\n")
        .or_else(|| head.strip_suffix("\r\n\r\n"))
        .unwrap_or(head);
    (head, Some(word))
}

/// `found` as yard reads it: without the filing line, and the word that
/// line held. Only an issue by yard's own login has such a line; on any
/// other author's issue the same text is the author's, and stays.
fn unmarked(
    github: &dyn GitHub,
    repo: &str,
    found: &PolledIssue,
) -> Result<(PolledIssue, Option<String>), SyncError> {
    let mut found = found.clone();
    let (body, word) = split_mark(&found.issue.body);
    let Some(word) = word.map(str::to_string) else {
        return Ok((found, None));
    };
    if found.issue.author != github.own_login(repo)? {
        return Ok((found, None));
    }
    found.issue.body = body.to_string();
    Ok((found, Some(word)))
}

/// A new filing word: 16 random bytes in hex.
fn new_word() -> Result<String, SyncError> {
    let mut bytes = [0_u8; 16];
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut bytes).map_err(|_| {
        SyncError::Port(PortError::Failed {
            port: "github",
            message: "no random bytes for a filing word".to_string(),
        })
    })?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// An open ticket whose issue was closed on GitHub: a close request, made
/// by the login that closed it (`docs/design/move.md`, section 5), unless
/// the close is already under way, or the merge that closes the issue is
/// done and the conductor's own close steps follow.
fn close_from_github(store: &Store, id: TicketId, found: &PolledIssue) -> Result<(), SyncError> {
    // A request that parked, and was unparked, is not under way: only the
    // dispatcher's own list of requests still open counts.
    // Only the ticket's latest run counts: a ticket a sighting opened again
    // keeps the merge and the close of its earlier one.
    let events = store.events_named(
        id,
        &[
            crate::store::TICKET_REOPENED,
            "merge.done",
            "after_merge.issue_closed",
        ],
    )?;
    let current = events
        .iter()
        .rposition(|event| event.name == crate::store::TICKET_REOPENED)
        .map_or(0, |at| at + 1);
    let under_way = store.close_requested()?.contains(&id)
        || events[current..].iter().any(|event| {
            matches!(
                event.name.as_str(),
                "merge.done" | "after_merge.issue_closed"
            )
        });
    if under_way {
        return Ok(());
    }
    let login = found.closed_by.as_deref().unwrap_or("unknown");
    let event = Event::CloseRequested {
        reason: format!("The issue was closed on GitHub by {login}."),
        by: format!("github:{login}"),
    };
    let (name, payload) = event.to_row().map_err(|error| {
        SyncError::Port(PortError::Failed {
            port: "github",
            message: error.to_string(),
        })
    })?;
    store.request_close(id, &name, &payload)?;
    Ok(())
}

/// How the issue of a closed ticket closes: done if the ticket merged.
fn close_how(store: &Store, id: TicketId) -> Result<IssueClose, SyncError> {
    Ok(match merged(store, id)? {
        true => IssueClose::Completed,
        false => IssueClose::NotPlanned,
    })
}

/// The ticket merged.
fn merged(store: &Store, id: TicketId) -> Result<bool, SyncError> {
    Ok(store.last_event_named(id, "merge.done")?.is_some())
}

/// The resolution note of a closed ticket, as the close steps word it.
fn resolution_note(store: &Store, id: TicketId, merged: bool) -> Result<String, SyncError> {
    let done = store.last_event_named(id, "merge.done")?;
    let pr = done.as_ref().and_then(|payload| payload["pr"].as_u64());
    let commit = done
        .as_ref()
        .and_then(|payload| payload["commit"].as_str().map(str::to_string));
    Ok(match (merged, pr, commit) {
        (false, _, _) => "Closed without a merge.".to_string(),
        (_, Some(pr), Some(commit)) => format!("Resolved by #{pr}, merged as {commit}."),
        (_, Some(pr), None) => format!("Resolved by #{pr}."),
        (_, None, _) => "Resolved.".to_string(),
    })
}

/// Whether a ticket closed in the command's transaction (D-830-1) and its
/// issue has not been noted yet.
fn note_owed(store: &Store, id: TicketId) -> Result<bool, SyncError> {
    let owed = store
        .last_event_named(id, "after_merge.done")?
        .is_some_and(|payload| payload["note_owed"] == true);
    Ok(owed && store.last_event_named(id, "after_merge.noted")?.is_none())
}

/// Note and close the issue of a ticket the command closed at once, as the
/// close steps do, and record the note so it is owed no more.
fn settle_close(
    store: &Store,
    settings: &Repo,
    github: &dyn GitHub,
    repo: &str,
    ticket: &Ticket,
    issue: IssueNumber,
) -> Result<(), SyncError> {
    let merged = merged(store, ticket.id)?;
    let marker = format!("<!-- yard:resolution {} -->", ticket.id);
    let note = resolution_note(store, ticket.id, merged)?;
    github.post_resolution(repo, issue, &marker, &note)?;
    let port = |error: serde_json::Error| {
        SyncError::Port(PortError::Failed {
            port: "github",
            message: error.to_string(),
        })
    };
    if settings.close_issue.closes(merged) {
        github.close_issue(repo, issue, close_how(store, ticket.id)?)?;
        let (name, payload) = Event::IssueClosed { issue }.to_row().map_err(port)?;
        store.append_event(ticket.id, &name, &payload)?;
    }
    let (name, payload) = Event::ResolutionNoted { issue }.to_row().map_err(port)?;
    store.append_event(ticket.id, &name, &payload)?;
    Ok(())
}

/// An issue just filed for `ticket`: closed at once when the ticket closed
/// before its issue was filed, unless the repo's `close_issue` leaves it
/// open. Then nothing is recorded, so later polls leave it open too.
fn close_filed(
    store: &Store,
    settings: &Repo,
    github: &dyn GitHub,
    repo: &str,
    ticket: &Ticket,
    issue: IssueNumber,
) -> Result<(), SyncError> {
    if ticket.state != TicketState::Closed {
        return Ok(());
    }
    let merged = merged(store, ticket.id)?;
    // The conductor finished closing the ticket while it had no issue, so
    // the note is posted here whichever way the key goes (D-654-1).
    let marker = format!("<!-- yard:resolution {} -->", ticket.id);
    let note = resolution_note(store, ticket.id, merged)?;
    github.post_resolution(repo, issue, &marker, &note)?;
    if settings.close_issue.closes(merged) {
        github.close_issue(repo, issue, close_how(store, ticket.id)?)?;
        // Recorded as the close steps record it, so the poll keeps the issue
        // closed if someone reopens it.
        if !closed_issue(store, ticket.id)? {
            let (name, payload) = Event::IssueClosed { issue }.to_row().map_err(|error| {
                SyncError::Port(PortError::Failed {
                    port: "github",
                    message: error.to_string(),
                })
            })?;
            store.append_event(ticket.id, &name, &payload)?;
        }
    }
    Ok(())
}

/// The ticket was closed by `yard ticket return`.
fn returned(store: &Store, id: TicketId) -> Result<bool, SyncError> {
    Ok(store
        .last_event_named(id, crate::store::TICKET_RETURNED)?
        .is_some())
}

/// The ticket's issue was closed by its close steps.
fn closed_issue(store: &Store, id: TicketId) -> Result<bool, SyncError> {
    Ok(store
        .last_event_named(id, "after_merge.issue_closed")?
        .is_some())
}

/// The archive row that keeps an issue's text yard wrote over: a comment
/// of the issue, by an author GitHub does not name.
fn replaced(repo: &str, issue: &Issue, updated_at: &str) -> ArchiveRow {
    ArchiveRow {
        repo: repo.to_string(),
        issue: issue.number,
        comment: true,
        title: issue.title.clone(),
        author: "github:unknown".to_string(),
        body: format!(
            "The issue read as follows until yard wrote its ticket's text back.\n\n# {}\n\n{}",
            issue.title, issue.body
        ),
        url: format!(
            "https://github.com/{repo}/issues/{}#yard-replaced-{updated_at}",
            issue.number
        ),
    }
}

/// The marker in every comment yard writes on an issue itself, such as
/// `<!-- yard:resolution t-N -->`. Such a comment is yard's own and never
/// an outside comment.
const YARD_MARK: &str = "<!-- yard:";

/// One notice from `yardd` to the triage role holding the new comments of
/// people outside the team (D-165-1, item 1). A brief shows its headline
/// only.
fn outside_topic(
    store: &Store,
    settings: &Repo,
    triage: &str,
    ticket: &Ticket,
    issue: &Issue,
    new: &[&IssueComment],
) -> Result<Option<i64>, SyncError> {
    let outside: Vec<&&IssueComment> = new
        .iter()
        .filter(|comment| !settings.team_logins.contains(&comment.author))
        .filter(|comment| !comment.body.contains(YARD_MARK))
        .collect();
    if outside.is_empty() {
        return Ok(None);
    }
    let mut body = format!(
        "{} {}:\n",
        outside_comments_headline(issue.number),
        ticket.id
    );
    for comment in outside {
        body.push_str(&format!(
            "\n{} ({}):\n{}\n",
            comment.author,
            comment.url,
            comment.body.trim_end()
        ));
    }
    let headline = outside_comments_headline(issue.number);
    Ok(Some(triage_topic(
        store, triage, ticket.id, body, &headline,
    )?))
}

/// A notice from `yardd` to the triage role about `ticket`, in no thread
/// (console-api, What `yardd` posts): the role acts on the outside text
/// in `body`, and a brief shows `headline`, the notice's first line.
fn triage_topic(
    store: &Store,
    triage: &str,
    ticket: TicketId,
    body: String,
    headline: &str,
) -> Result<i64, SyncError> {
    let post = store.yardd_notice(&NewPost {
        sender: YARDD.to_string(),
        addressee: Some(triage.to_string()),
        kind: PostKind::Post,
        ticket: Some(ticket),
        reply_to: None,
        body: crate::store::headed(headline, &body),
    })?;
    Ok(post.id)
}

/// Keep the text of `issue` that yard is about to write over, and tell the
/// triage role in a notice, once: a retry of the same edit finds the archive
/// row and posts nothing more.
fn keep_replaced(
    store: &Store,
    triage: &str,
    repo: &str,
    ticket: TicketId,
    issue: &Issue,
    updated_at: &str,
) -> Result<(), SyncError> {
    store.atomically(|| -> Result<(), SyncError> {
        let kept = store.archive_new(&[replaced(repo, issue, updated_at)])?;
        if kept.is_empty() {
            return Ok(());
        }
        let body = format!(
            "{} {ticket}: yard wrote its text over an edit made on GitHub. The replaced \
             text, kept in the archive:\n\n# {}\n\n{}\n",
            replaced_text_headline(issue.number),
            issue.title,
            issue.body.trim_end()
        );
        triage_topic(
            store,
            triage,
            ticket,
            body,
            &replaced_text_headline(issue.number),
        )?;
        Ok(())
    })
}

/// Whether `text`, a title or body on GitHub, is an edit made there since
/// yard last wrote `before`: it is neither `before` nor `clean(before)`, the
/// form the redactor writes it in. yard's own redaction is not an edit
/// (move.md, section 5).
fn edited(text: &str, before: &str, clean: Clean<'_>) -> Result<bool, PortError> {
    Ok(text != before && text != clean(before)?)
}

/// What `issue` holds, for an issue yard filed and did not record: the
/// ticket may have changed since, so the issue's own text, not the ticket's,
/// is what yard last wrote.
fn held(issue: &Issue) -> Published {
    Published {
        title: issue.title.clone(),
        body: issue.body.clone(),
        labels: issue.labels.clone(),
        milestone: issue.milestone.clone(),
    }
}

/// What yard writes to an issue for `ticket`.
fn published(ticket: &Ticket) -> Published {
    Published {
        title: ticket.title.clone(),
        body: ticket.body.clone(),
        labels: ticket.labels.clone(),
        milestone: ticket.milestone.clone(),
    }
}

/// Make `issue` match `ticket`: its text, its carried labels, its
/// milestone. Labels the repo does not carry are left alone (D-165-1,
/// item 4).
fn write_back(
    github: &dyn GitHub,
    settings: &Repo,
    repo: &str,
    issue: &Issue,
    ticket: &Ticket,
    clean: Clean<'_>,
) -> Result<(), SyncError> {
    let mut write = IssueWrite::default();
    let title = clean(&ticket.title)?;
    if issue.title != title {
        write.title = Some(title);
    }
    let body = clean(&ticket.body)?;
    if issue.body != body {
        write.body = Some(body);
    }
    // The fence label stays whatever the carried globs match (D-165-1,
    // item 4): yard neither adds it back nor takes it off.
    let on_issue: Vec<String> = carried(settings, &issue.labels)
        .into_iter()
        .filter(|label| Some(label) != settings.only_label.as_ref())
        .collect();
    let wanted = carried(settings, &ticket.labels);
    write.add_labels = wanted
        .iter()
        .filter(|label| !on_issue.contains(label) && Some(*label) != settings.only_label.as_ref())
        .cloned()
        .collect();
    write.remove_labels = on_issue
        .into_iter()
        .filter(|label| !wanted.contains(label))
        .collect();
    if issue.milestone != ticket.milestone {
        write.milestone = Some(ticket.milestone.clone());
    }
    if !write.is_empty() {
        github.write_issue(repo, issue.number, &write)?;
    }
    Ok(())
}

/// Write yard's side to GitHub: file an issue for each ticket of `repo`
/// made in yard that wants one, and write each change to a published
/// ticket since yard last wrote it. Before it writes a title or body it
/// reads the issue: text on GitHub that yard did not write is kept in the
/// archive first, as the poll keeps it.
pub(crate) fn publish(
    store: &Store,
    config: &Config,
    github: &dyn GitHub,
    repo: &str,
    clean: Clean<'_>,
) -> Result<(), SyncError> {
    let Some(settings) = config.repos.get(repo) else {
        return Ok(());
    };
    for id in store.issues_wanted(repo)? {
        // Another sync, in another connection, may be filing it.
        if !store.claim_filing(id, FILING_LEASE)? {
            continue;
        }
        let filed = file_issue(store, settings, github, repo, id);
        if filed.is_err() {
            store.release_filing(id)?;
        }
        filed?;
    }
    publish_changes(
        store,
        settings,
        config.repo_triage(repo),
        github,
        repo,
        clean,
    )
}

/// How long one sync's claim on filing a ticket's issue holds, if the sync
/// stops before it records the issue.
const FILING_LEASE: std::time::Duration = std::time::Duration::from_secs(10 * 60);

/// File the issue of ticket `id`, or link the one an earlier filing made.
fn file_issue(
    store: &Store,
    settings: &Repo,
    github: &dyn GitHub,
    repo: &str,
    id: TicketId,
) -> Result<(), SyncError> {
    let ticket = store.ticket(id)?;
    let word = match store.filing(id)? {
        Some(word) => {
            // An earlier filing may have reached GitHub without its
            // number reaching the store: look for it before filing again.
            let own = github.own_login(repo)?;
            let earlier = github.issues_since(repo, None)?.into_iter().find(|polled| {
                polled.issue.author == own
                    && split_mark(&polled.issue.body).1 == Some(word.as_str())
            });
            if let Some(earlier) = earlier {
                // The issue may have gained a skip label, or lost the trial
                // label, since it was filed: then it is not yard's. Nothing
                // is linked, closed or filed; the claim runs out and the
                // next sync looks again.
                let labels = &earlier.issue.labels;
                if skipped(settings, labels) || !fenced(settings, labels) {
                    return Ok(());
                }
                let mut issue = earlier.issue;
                issue.body = split_mark(&issue.body).0.to_string();
                link_filed(
                    store,
                    settings,
                    github,
                    repo,
                    id,
                    issue.number,
                    &held(&issue),
                )?;
                return Ok(());
            }
            word
        }
        None => {
            let word = new_word()?;
            store.set_filing(id, &word)?;
            word
        }
    };
    let mut labels = carried(settings, &ticket.labels);
    if let Some(label) = &settings.only_label
        && !labels.contains(label)
    {
        labels.push(label.clone());
    }
    let issue = github.create_issue(&NewIssue {
        repo: repo.to_string(),
        title: ticket.title.clone(),
        body: mark(&ticket.body, &word),
        labels,
        milestone: ticket.milestone.clone(),
    })?;
    link_filed(
        store,
        settings,
        github,
        repo,
        id,
        issue,
        &published(&ticket),
    )?;
    Ok(())
}

/// Write each change to a published ticket since yard last wrote it. Only
/// marked tickets are read ([`Store::issue_marks`]); a ticket keeps its mark
/// until its issue needs nothing more.
fn publish_changes(
    store: &Store,
    settings: &Repo,
    triage: &str,
    github: &dyn GitHub,
    repo: &str,
    clean: Clean<'_>,
) -> Result<(), SyncError> {
    let mut same = Vec::new();
    let result = publish_marked(store, settings, triage, github, repo, clean, &mut same);
    // Those before a failure are done with, whatever it was.
    store.clear_issue_marks(&same)?;
    result
}

/// [`publish_changes`]'s pass over the marks. Those of tickets that need
/// nothing written go into `same`, for the caller to clear together.
fn publish_marked(
    store: &Store,
    settings: &Repo,
    triage: &str,
    github: &dyn GitHub,
    repo: &str,
    clean: Clean<'_>,
    same: &mut Vec<IssueMark>,
) -> Result<(), SyncError> {
    for mark in store.issue_marks(repo)? {
        // Read after its mark, so a change made from here on marks it anew.
        let ticket = store.ticket(mark.ticket)?;
        let Some(issue) = ticket.github_issue else {
            same.push(mark);
            continue;
        };
        // A closed ticket is read too: a change made before it closed is
        // written, and the poll's reopened check keeps its issue closed.
        if ticket.repo != repo || ticket.internal {
            same.push(mark);
            continue;
        }
        // A ticket sent back to the old tools has left yard's hands.
        if ticket.state == TicketState::Closed && returned(store, ticket.id)? {
            same.push(mark);
            continue;
        }
        if ticket.state == TicketState::Closed && note_owed(store, ticket.id)? {
            settle_close(store, settings, github, repo, &ticket, issue)?;
        }
        let now = published(&ticket);
        let Some(before) = store.published(ticket.id)? else {
            // Published before the sync kept what it wrote: the next poll
            // compares the issue with this.
            store.settle_issue_mark(mark, &now)?;
            continue;
        };
        if before == now {
            same.push(mark);
            continue;
        }
        let remote = github.polled_issue(repo, issue)?;
        // An issue with a skip label is never pulled, archived or written to.
        if skipped(settings, &remote.issue.labels) {
            continue;
        }
        let remote = unmarked(github, repo, &remote)?.0;
        if !fenced(settings, &remote.issue.labels) {
            continue;
        }
        let mut write = IssueWrite::default();
        let mut replaced_on_github = false;
        if now.title != before.title {
            write.title = Some(now.title.clone());
            replaced_on_github |= edited(&remote.issue.title, &before.title, clean)?
                && remote.issue.title != clean(&now.title)?;
        }
        if now.body != before.body {
            write.body = Some(now.body.clone());
            replaced_on_github |= edited(&remote.issue.body, &before.body, clean)?
                && remote.issue.body != clean(&now.body)?;
        }
        if replaced_on_github {
            if store.is_untriaged(ticket.id)? {
                // The poll takes an edit in before triage.
                continue;
            }
            keep_replaced(
                store,
                triage,
                repo,
                ticket.id,
                &remote.issue,
                &remote.updated_at,
            )?;
        }
        let (now_labels, before_labels) = (
            carried(settings, &now.labels),
            carried(settings, &before.labels),
        );
        write.add_labels = now_labels
            .iter()
            .filter(|label| !before_labels.contains(label))
            .filter(|label| Some(*label) != settings.only_label.as_ref())
            .cloned()
            .collect();
        write.remove_labels = before_labels
            .iter()
            .filter(|label| !now_labels.contains(label))
            .filter(|label| Some(*label) != settings.only_label.as_ref())
            .cloned()
            .collect();
        if now.milestone != before.milestone {
            write.milestone = Some(now.milestone.clone());
        }
        if !write.is_empty() {
            github.write_issue(repo, issue, &write)?;
        }
        store.settle_issue_mark(mark, &now)?;
    }
    Ok(())
}

mod milestones;
pub use milestones::{Told, retire_milestones};

#[cfg(test)]
mod tests;

#[cfg(test)]
mod close_issue_tests;
