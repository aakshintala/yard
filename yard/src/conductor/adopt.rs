//! `yard adopt`: take a head a role pushed by hand as the ticket's pushed
//! head, after a `head_moved` park.

use serde_json::json;

use super::drive::ConductorError;
use super::event::Event;
use super::position::Facts;
use super::step::ParkReason;
use crate::ports::git::{Git, Worktree};
use crate::ports::github::GitHub;
use crate::store::{EventRow, Store, StoreError};
use crate::types::{CommitSha, PrNumber, TicketId};

/// Adopt the PR's head on GitHub as the ticket's pushed head and let the
/// ticket run again. Allowed only when the last record is a `head_moved`
/// park, the worktree is clean and is at that head, or is moved to it (see
/// [`verify`]), and the head descends from the last pushed commit, or, with `rewritten`, does not: a
/// branch whose history was rewritten after review. `rewritten` permits a
/// rewrite and claims none: a head that descends adopts as without it, and
/// `head.adopted` records `rewritten: false`. Appends `head.adopted` and
/// `unparked` in one transaction and returns both rows; a condition that does
/// not hold fails with [`StoreError::Refused`] naming it, and writes nothing.
pub fn adopt(
    store: &Store,
    git: &dyn Git,
    github: &dyn GitHub,
    ticket: TicketId,
    by: &str,
    note: &str,
    rewritten: bool,
) -> Result<Vec<EventRow>, ConductorError> {
    let refused = |reason: String| ConductorError::Store(StoreError::Refused { ticket, reason });
    let rows = store.events(ticket)?;
    head_moved_park(ticket, &rows).map_err(refused)?;
    let last = rows.last().map(|row| row.seq);
    let events = rows
        .iter()
        .map(|row| {
            Event::from_row(row).map_err(|source| ConductorError::BadEvent {
                seq: row.seq,
                name: row.name.clone(),
                source,
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let facts = Facts::fold(&events);
    let (Some(worktree), Some(pushed), Some(pr)) = (&facts.worktree, &facts.pushed, facts.pr)
    else {
        return Err(refused(format!(
            "{ticket}'s record has no worktree, pushed commit or pull request to adopt a head on"
        )));
    };
    if note.trim().is_empty() {
        return Err(refused("the note is blank".to_string()));
    }
    let repo = store.ticket(ticket)?.repo;
    let (head, descends) = verify(
        git, github, &repo, ticket, worktree, pushed, pr, rewritten, None,
    )?;
    let adopted_head = head.clone();
    let adopted = Event::HeadAdopted {
        from: pushed.clone(),
        commit: head,
        by: by.to_string(),
        note: note.trim().to_string(),
        rewritten: !descends,
        abandoned: (!descends).then(|| pushed.clone()),
    }
    .to_row()
    .map_err(StoreError::Json)?;
    let unparked = (crate::dispatcher::UNPARKED.to_string(), json!({ "by": by }));
    // The park read above must still be the last record: anything appended
    // since, an unpark or another pass's work, refuses the adoption.
    // The worktree and GitHub are read again inside that transaction, so a
    // push or an edit since the first read refuses the adoption too.
    let unchanged = |rows: &[EventRow]| {
        match rows.last() {
            Some(row) if Some(row.seq) == last => {}
            _ => {
                return Err(format!(
                    "{ticket}'s record changed while the adoption was checked"
                ));
            }
        }
        match verify(
            git,
            github,
            &repo,
            ticket,
            worktree,
            pushed,
            pr,
            rewritten,
            Some(&adopted_head),
        ) {
            Ok((again, again_descends)) if again == adopted_head && again_descends == descends => {
                Ok(())
            }
            Ok((again, _)) => Err(format!(
                "the worktree's head changed from {adopted_head} to {again} while the adoption was checked"
            )),
            Err(ConductorError::Store(StoreError::Refused { reason, .. })) => Err(reason),
            Err(other) => Err(other.to_string()),
        }
    };
    Ok(store.append_events_if(ticket, unchanged, &[adopted, unparked])?)
}

/// Whether the record's last row, past any `park.moved`, is a `head_moved`
/// park.
fn head_moved_park(ticket: TicketId, rows: &[EventRow]) -> Result<(), String> {
    match crate::store::last_record(rows).map(Event::from_row) {
        Some(Ok(Event::Parked(report))) if report.reason == ParkReason::HeadMoved => Ok(()),
        _ => Err(format!("{ticket}'s last record is not a head_moved park")),
    }
}

/// The PR's head on GitHub, and whether it descends from the last pushed
/// commit, when the worktree is clean, the head descends or `rewritten`
/// permits one that does not, and the worktree is at that head; else the
/// refusal. A head pushed from another clone is not in the worktree: when it
/// descends from the worktree's head, or `rewritten` is given and the
/// worktree's head holds nothing that was not pushed, the clean worktree is
/// moved to it (fetched by `is_ancestor`, then `reset`) before the last read,
/// but only when `apply` is set: the check before the transaction moves
/// nothing, and the one inside it moves the worktree last.
/// The worktree is read last, after GitHub and the fetch `is_ancestor` makes,
/// so an edit or a commit made while those wait is seen. One made after this
/// last read is the next pass's to catch, as on any head: a commit is
/// `worktree.moved`, checked and reviewed before any push or merge.
#[allow(clippy::too_many_arguments)]
fn verify(
    git: &dyn Git,
    github: &dyn GitHub,
    repo: &str,
    ticket: TicketId,
    worktree: &Worktree,
    pushed: &CommitSha,
    pr: PrNumber,
    rewritten: bool,
    apply: Option<&CommitSha>,
) -> Result<(CommitSha, bool), ConductorError> {
    let refused = |reason: String| ConductorError::Store(StoreError::Refused { ticket, reason });
    let head = git.current_head(worktree)?;
    let shown = github.fetch_pr(repo, pr)?.head;
    let follow = shown != head;
    if follow && !git.is_ancestor(worktree, &head, &shown)? {
        if !rewritten {
            return Err(refused(format!(
                "the worktree's head {head} is not the pull request's head {shown} on GitHub, \
                 and {shown} does not descend from it; give --rewritten to reset the worktree \
                 to a branch whose history was rewritten"
            )));
        }
        if !git.is_ancestor(worktree, &head, pushed)? {
            return Err(refused(format!(
                "the worktree's head {head} is not the pull request's head {shown} on GitHub \
                 and holds commits never pushed; resetting the worktree would drop them"
            )));
        }
    }
    let descends = git.is_ancestor(worktree, pushed, &shown)?;
    if !descends && !rewritten {
        return Err(refused(format!(
            "the head {shown} does not descend from the last pushed commit {pushed}; \
             give --rewritten to adopt a branch whose history was rewritten"
        )));
    }
    if apply.is_some() && follow {
        // A commit made while GitHub or the ancestry was awaited is not
        // dropped by the reset.
        let again = git.current_head(worktree)?;
        if again != head {
            return Err(refused(format!(
                "the worktree's head moved from {head} to {again} while it was checked"
            )));
        }
    }
    if git.changed(worktree)? {
        return Err(refused(format!(
            "the worktree {} has uncommitted changes",
            worktree.path.display()
        )));
    }
    let Some(expected) = apply else {
        // The preliminary check moves nothing: a refused adoption leaves the
        // worktree where it was.
        return Ok((shown, descends));
    };
    if &shown != expected {
        // GitHub moved since the preliminary check: refuse before the
        // worktree is moved to a head that was never checked.
        return Err(refused(format!(
            "the pull request's head changed from {expected} to {shown} while the adoption was checked"
        )));
    }
    if follow {
        git.reset_keep(worktree, &shown)?;
    }
    let now = git.current_head(worktree)?;
    if now != shown {
        return Err(refused(format!(
            "the worktree's head moved from {shown} to {now} while it was checked"
        )));
    }
    Ok((shown, descends))
}
