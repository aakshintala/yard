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
    ArchiveRow, Hold, NewPost, PostKind, Published, Store, StoreError, Ticket, TicketEdit,
    TicketState, YARDD, outside_comments_headline,
};
use crate::types::{IssueNumber, TicketId};

#[derive(Debug, thiserror::Error)]
pub enum SyncError {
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
pub struct Polled {
    /// Tickets made from new issues.
    pub made: Vec<TicketId>,
    /// Topics opened with outside comments.
    pub topics: Vec<i64>,
}

/// Text as it reads once it has gone through the redactor.
pub type Clean<'a> = &'a dyn Fn(&str) -> String;

/// Read `repo`'s issues changed since the last poll and bring each into
/// the store; then end every `issue` hold of `repo` whose issue closed.
pub fn poll(
    store: &Store,
    config: &Config,
    github: &dyn GitHub,
    repo: &str,
    clean: Clean<'_>,
) -> Result<Polled, SyncError> {
    let mut polled = Polled::default();
    let Some(settings) = config.repos.get(repo) else {
        return Ok(polled);
    };
    let since = store.poll_since(repo, settings.only_label.as_deref())?;
    let issues = github.issues_since(repo, since.as_deref())?;
    let mut cursor = since;
    for listed in &issues {
        if cursor
            .as_deref()
            .is_none_or(|at| listed.updated_at.as_str() > at)
        {
            cursor = Some(listed.updated_at.clone());
        }
        let (found, filing) = unmarked(listed);
        let found = &found;
        let issue = &found.issue;
        let skipped = issue
            .labels
            .iter()
            .any(|label| settings.import.skip_labels.contains(label));
        if skipped {
            continue;
        }
        // Outside the fence an issue is not yard's, whether or not it has a
        // ticket.
        if !fenced(settings, &issue.labels) {
            continue;
        }
        let id = match store.ticket_for_issue(repo, issue.number)? {
            Some(id) => id,
            None => match filed_here(store, github, repo, issue, filing.as_deref())? {
                Some(id) => id,
                None if found.state == IssueState::Closed => {
                    let comments = github.issue_comments(repo, issue.number)?;
                    store.archive(&archive_rows(repo, issue, true, &comments))?;
                    continue;
                }
                None => {
                    let imported = polled_ticket(settings, repo, issue);
                    let Some(ticket) = store.import_ticket(&imported, &settings.import.triage)?
                    else {
                        continue;
                    };
                    store.set_published(ticket.id, &published(&ticket))?;
                    polled.made.push(ticket.id);
                    ticket.id
                }
            },
        };
        if let Some(topic) = ticketed(store, settings, github, repo, id, found, clean)? {
            polled.topics.push(topic);
        }
    }
    store.end_issue_holds(|named, issue| -> Result<bool, SyncError> {
        if named != repo {
            return Ok(false);
        }
        Ok(github.issue_state(repo, issue)? == IssueState::Closed)
    })?;
    if let Some(cursor) = cursor {
        store.set_poll_since(repo, &cursor, settings.only_label.as_deref())?;
    }
    Ok(polled)
}

/// Bring one issue that has a ticket into the store, and put yard's side
/// back on the issue. Returns the topic opened with outside comments.
fn ticketed(
    store: &Store,
    settings: &Repo,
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
        let added: BTreeSet<String> = store
            .archive_new(&archive_rows(repo, issue, false, &comments))?
            .into_iter()
            .map(|row| row.url)
            .collect();
        let new: Vec<&IssueComment> = comments
            .iter()
            .filter(|comment| added.contains(&comment.url))
            .collect();
        if new
            .iter()
            .any(|comment| settings.sighting_logins.contains(&comment.author))
        {
            store.clear_hold(id, Some(&Hold::Sighting))?;
        }
        outside_topic(store, settings, &store.ticket(id)?, issue, &new)
    })?;
    let mut ticket = store.ticket(id)?;
    if ticket.state == TicketState::Closed {
        // Reopened on GitHub: the ticket stays closed, so the issue does.
        if found.state == IssueState::Open && closed_issue(store, id)? {
            github.close_issue(repo, issue.number, close_how(store, id)?)?;
        }
        return Ok(topic);
    }
    if found.state == IssueState::Closed {
        close_from_github(store, id, found)?;
        return Ok(topic);
    }
    let before = store.published(id)?.unwrap_or_else(|| published(&ticket));
    let edited = issue.title != clean(&before.title) || issue.body != clean(&before.body);
    if edited && store.is_untriaged(id)? {
        if issue.title != ticket.title || issue.body != ticket.body {
            let by = format!("github:{}", issue.author);
            // The API does not say who edited, so the text is outside text
            // even when the issue's author is on the team.
            store.mark_outside(id)?;
            ticket = store
                .edit_ticket(
                    id,
                    &TicketEdit {
                        at: Some(ticket.revision),
                        title: Some(&issue.title),
                        body: Some(&issue.body),
                        by: &by,
                        running: true,
                    },
                )?
                .0;
        }
    } else if edited {
        store.archive(&[replaced(repo, issue, &found.updated_at)])?;
    }
    write_back(github, settings, repo, issue, &ticket, clean)?;
    store.set_published(id, &published(&ticket))?;
    Ok(topic)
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
/// that wants an issue, filed by yard's own login. Links them, so the issue
/// is not a new ticket and the ticket is not given a second issue. Neither
/// text nor the word alone links: the word is public, so anyone can copy it
/// into an issue; only yard's own login filed the real one.
fn filed_here(
    store: &Store,
    github: &dyn GitHub,
    repo: &str,
    issue: &Issue,
    filing: Option<&str>,
) -> Result<Option<TicketId>, SyncError> {
    if filing.is_none() || issue.author != github.own_login(repo)? {
        return Ok(None);
    }
    let Some(id) = filing
        .map(|word| store.wanted_by_filing(repo, word))
        .transpose()?
        .flatten()
    else {
        return Ok(None);
    };
    store.set_issue(id, issue.number, &published(&store.ticket(id)?))?;
    Ok(Some(id))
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
/// line held.
fn unmarked(found: &PolledIssue) -> (PolledIssue, Option<String>) {
    let (body, word) = split_mark(&found.issue.body);
    let mut found = found.clone();
    found.issue.body = body.to_string();
    (found, word.map(str::to_string))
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
    let under_way = store.events(id)?.iter().any(|event| {
        matches!(
            event.name.as_str(),
            "close.requested" | "merge.done" | "after_merge.issue_closed"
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
    Ok(
        match store
            .events(id)?
            .iter()
            .any(|event| event.name == "merge.done")
        {
            true => IssueClose::Completed,
            false => IssueClose::NotPlanned,
        },
    )
}

/// An issue just filed for `ticket`: closed at once when the ticket closed
/// before its issue was filed.
fn close_filed(
    store: &Store,
    github: &dyn GitHub,
    repo: &str,
    ticket: &Ticket,
    issue: IssueNumber,
) -> Result<(), SyncError> {
    if ticket.state == TicketState::Closed {
        github.close_issue(repo, issue, close_how(store, ticket.id)?)?;
    }
    Ok(())
}

/// The ticket's issue was closed by its close steps.
fn closed_issue(store: &Store, id: TicketId) -> Result<bool, SyncError> {
    Ok(store
        .events(id)?
        .iter()
        .any(|event| event.name == "after_merge.issue_closed"))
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

/// One topic from `yardd` to the triage role holding the new comments of
/// people outside the team (D-165-1, item 1). A brief shows its headline
/// only.
fn outside_topic(
    store: &Store,
    settings: &Repo,
    ticket: &Ticket,
    issue: &Issue,
    new: &[&IssueComment],
) -> Result<Option<i64>, SyncError> {
    let outside: Vec<&&IssueComment> = new
        .iter()
        .filter(|comment| {
            !comment.author.ends_with("[bot]") && !settings.team_logins.contains(&comment.author)
        })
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
    let post = store.new_post_headed(
        &NewPost {
            sender: YARDD.to_string(),
            addressee: Some(settings.import.triage.clone()),
            kind: PostKind::Note,
            ticket: Some(ticket.id),
            reply_to: None,
            body,
        },
        &[],
        &[],
        Some(&outside_comments_headline(issue.number)),
    )?;
    Ok(Some(post.id))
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
    let title = clean(&ticket.title);
    if issue.title != title {
        write.title = Some(title);
    }
    let body = clean(&ticket.body);
    if issue.body != body {
        write.body = Some(body);
    }
    // The fence label stays whatever the carried globs match (D-165-1,
    // item 4): yard neither adds it back nor takes it off.
    let on_issue: Vec<String> = carried(settings, &issue.labels)
        .into_iter()
        .filter(|label| Some(label) != settings.only_label.as_ref())
        .collect();
    write.add_labels = ticket
        .labels
        .iter()
        .filter(|label| !on_issue.contains(label) && Some(*label) != settings.only_label.as_ref())
        .cloned()
        .collect();
    write.remove_labels = on_issue
        .into_iter()
        .filter(|label| !ticket.labels.contains(label))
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
pub fn publish(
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
                    store.set_issue(id, earlier.issue.number, &published(&ticket))?;
                    close_filed(store, github, repo, &ticket, earlier.issue.number)?;
                    continue;
                }
                word
            }
            None => {
                let word = new_word()?;
                store.set_filing(id, &word)?;
                word
            }
        };
        let mut labels = ticket.labels.clone();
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
        store.set_issue(id, issue, &published(&ticket))?;
        close_filed(store, github, repo, &ticket, issue)?;
    }
    for ticket in store.list_tickets()? {
        let Some(issue) = ticket.github_issue else {
            continue;
        };
        if ticket.repo != repo || ticket.internal || ticket.state == TicketState::Closed {
            continue;
        }
        let now = published(&ticket);
        let Some(before) = store.published(ticket.id)? else {
            // Published before the sync kept what it wrote: the next poll
            // compares the issue with this.
            store.set_published(ticket.id, &now)?;
            continue;
        };
        if before == now {
            continue;
        }
        let remote = unmarked(&github.polled_issue(repo, issue)?).0;
        if !fenced(settings, &remote.issue.labels) {
            continue;
        }
        let mut write = IssueWrite::default();
        let mut replaced_on_github = false;
        if now.title != before.title {
            write.title = Some(now.title.clone());
            replaced_on_github |= remote.issue.title != clean(&before.title)
                && remote.issue.title != clean(&now.title);
        }
        if now.body != before.body {
            write.body = Some(now.body.clone());
            replaced_on_github |=
                remote.issue.body != clean(&before.body) && remote.issue.body != clean(&now.body);
        }
        if replaced_on_github {
            if store.is_untriaged(ticket.id)? {
                // The poll takes an edit in before triage.
                continue;
            }
            store.archive(&[replaced(repo, &remote.issue, &remote.updated_at)])?;
        }
        write.add_labels = now
            .labels
            .iter()
            .filter(|label| !before.labels.contains(label))
            .filter(|label| Some(*label) != settings.only_label.as_ref())
            .cloned()
            .collect();
        write.remove_labels = before
            .labels
            .iter()
            .filter(|label| !now.labels.contains(label))
            .filter(|label| Some(*label) != settings.only_label.as_ref())
            .cloned()
            .collect();
        if now.milestone != before.milestone {
            write.milestone = Some(now.milestone.clone());
        }
        if !write.is_empty() {
            github.write_issue(repo, issue, &write)?;
        }
        store.set_published(ticket.id, &now)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
