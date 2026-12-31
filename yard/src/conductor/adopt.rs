//! `yard adopt`: take a head a role pushed by hand as the ticket's pushed
//! head, after a `head_moved` park.

use crate::ports::github::reader::reading;
use serde_json::json;

use super::drive::ConductorError;
use super::event::Event;
use super::position::Facts;
use super::step::ParkReason;
use crate::ports::git::{Git, Worktree};
use crate::ports::github::GitHub;
use crate::store::{EventRow, Store, StoreError};
use crate::types::{CommitSha, TicketId};

/// Adopt the PR's head on GitHub as the ticket's pushed head and let the
/// ticket run again. Allowed only when the last record is a `head_moved`
/// park, the worktree is clean and is at that head, or is moved to it
/// before the record is written, while the ticket is parked (see [`check`] and [`move_worktree`]), and the head descends from the last pushed commit, or, with `rewritten`, does not: a
/// branch whose history was rewritten after review. `rewritten` permits a
/// rewrite and claims none: a head that descends adopts as without it, and
/// `head.adopted` records `rewritten: false`. Appends `head.adopted` and
/// `unparked` in one transaction and returns both rows; a condition that does
/// not hold fails with [`StoreError::Refused`] naming it, and writes and moves
/// nothing. If the move fails the ticket stays parked and adopt can be run
/// again; if the record is refused after the move, the worktree is put back.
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
    let (last, facts) = parked_state(store, ticket)?;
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
    // The worktree's host is asked first: a host that is down is reported
    // before GitHub is read.
    git.current_head(worktree)?;
    // GitHub's head is read once: every later step uses this commit, never
    // the branch name.
    let _reading = reading("conductor::adopt");
    let shown = github.fetch_pr(&repo, pr)?.head;
    let check = || check(git, ticket, worktree, pushed, &shown, rewritten);
    let Checked { head, descends } = check()?;
    let adopted = Event::HeadAdopted {
        from: pushed.clone(),
        commit: shown.clone(),
        by: by.to_string(),
        note: note.trim().to_string(),
        rewritten: !descends,
        abandoned: (!descends).then(|| pushed.clone()),
    }
    .to_row()
    .map_err(StoreError::Json)?;
    let unparked = (crate::dispatcher::UNPARKED.to_string(), json!({ "by": by }));
    // The worktree moves first, while the ticket is still parked and no lane
    // writes it. If the move fails the ticket stays parked, so adopt can be
    // run again.
    if head != shown {
        move_worktree(git, worktree, &head, &shown).map_err(refused)?;
    }
    // The park read above must still be the last record: anything appended
    // since, an unpark or another pass's work, refuses the adoption.
    // The worktree is read again inside that transaction, so an edit or a
    // commit since the move refuses the adoption too.
    let unchanged = || {
        let now = store
            .last_event_but(ticket, &[])
            .map_err(|e| e.to_string())?;
        if now.map(|row| row.seq) != Some(last) {
            return Err(format!(
                "{ticket}'s record changed while the adoption was checked"
            ));
        }
        match check() {
            Ok(again) if again.head == shown && again.descends == descends => Ok(()),
            Ok(again) => Err(format!(
                "the worktree's head changed from {shown} to {} while the adoption was checked",
                again.head
            )),
            Err(ConductorError::Store(StoreError::Refused { reason, .. })) => Err(reason),
            Err(other) => Err(other.to_string()),
        }
    };
    match store.append_events_checked(ticket, unchanged, &[adopted, unparked]) {
        Ok(rows) => Ok(rows),
        Err(error) => {
            // Nothing was recorded: put the worktree back where it was, but
            // only while its head is still the one the move put there. A
            // head made since is someone's work: reset would drop it.
            if head != shown {
                match git.current_head(worktree) {
                    Ok(now) if now == shown => {
                        if let Err(e) = git.reset_keep(worktree, &head) {
                            return Err(refused(format!(
                                "{error}, and the worktree could not be put back at {head}: {e}"
                            )));
                        }
                    }
                    Ok(now) => {
                        return Err(refused(format!(
                            "{error}; the worktree is left at {now}, which is not the head the adoption moved it to"
                        )));
                    }
                    Err(e) => {
                        return Err(refused(format!(
                            "{error}, and the worktree's head was not read to put it back: {e}"
                        )));
                    }
                }
            }
            Err(error.into())
        }
    }
}

/// The seq of the ticket's last event, and what its record says, from the kept
/// state. Refused unless the ticket is parked `head_moved`. A state that is
/// not there to read is folded from the history, whose bad event is named.
fn parked_state(store: &Store, ticket: TicketId) -> Result<(i64, Facts), ConductorError> {
    let refused = |reason: String| ConductorError::Store(StoreError::Refused { ticket, reason });
    match store.kept(ticket) {
        Ok(kept) => {
            head_moved_park(ticket, kept.record.as_ref()).map_err(refused)?;
            if let Ok(state) = kept.state {
                return Ok((kept.seq, state.facts));
            }
        }
        Err(StoreError::StateNotReady { .. }) => {}
        Err(error) => return Err(error.into()),
    }
    let rows = store.events(ticket)?;
    head_moved_park(ticket, crate::store::last_record(&rows)).map_err(refused)?;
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
    let last = rows.last().map_or(0, |row| row.seq);
    Ok((last, Facts::fold(&events)))
}

/// Whether `last`, the record's last row past any `park.moved`, is a
/// `head_moved` park.
fn head_moved_park(ticket: TicketId, last: Option<&EventRow>) -> Result<(), String> {
    match last.map(Event::from_row) {
        Some(Ok(Event::Parked(report))) if report.reason == ParkReason::HeadMoved => Ok(()),
        _ => Err(format!("{ticket}'s last record is not a head_moved park")),
    }
}

/// What [`check`] read: the worktree's head, and whether the PR's head
/// descends from the last pushed commit.
struct Checked {
    head: CommitSha,
    descends: bool,
}

/// Whether `shown`, the PR's head on GitHub, can be adopted: the worktree is
/// clean, `shown` descends from the worktree's head or `rewritten` permits
/// one that does not and the worktree's head holds nothing that was not
/// pushed, and `shown` descends from the last pushed commit or `rewritten`
/// permits one that does not. A head pushed from another clone is not in the
/// worktree: `is_ancestor` fetches it. This only reads: it moves nothing, so
/// a refused adoption leaves the worktree where it was. The worktree is read
/// last, after the fetch `is_ancestor` makes, so an edit or a commit made
/// while that waits is seen.
fn check(
    git: &dyn Git,
    ticket: TicketId,
    worktree: &Worktree,
    pushed: &CommitSha,
    shown: &CommitSha,
    rewritten: bool,
) -> Result<Checked, ConductorError> {
    let refused = |reason: String| ConductorError::Store(StoreError::Refused { ticket, reason });
    let head = git.current_head(worktree)?;
    if shown != &head && !git.is_ancestor(worktree, &head, shown)? {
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
    let descends = git.is_ancestor(worktree, pushed, shown)?;
    if !descends && !rewritten {
        return Err(refused(format!(
            "the head {shown} does not descend from the last pushed commit {pushed}; \
             give --rewritten to adopt a branch whose history was rewritten"
        )));
    }
    let again = git.current_head(worktree)?;
    if again != head {
        return Err(refused(format!(
            "the worktree's head moved from {head} to {again} while it was checked"
        )));
    }
    if git.changed(worktree)? {
        return Err(refused(format!(
            "the worktree {} has uncommitted changes",
            worktree.path.display()
        )));
    }
    Ok(Checked { head, descends })
}

/// Move the worktree from `head` to `shown`, before the adoption is recorded.
/// Right before the reset it reads the head and the worktree again and moves
/// nothing if the head is not `head` or the worktree is not clean. The reset
/// is `Git::reset_keep`, which also refuses where it would overwrite an edit.
/// A commit or an edit in the instant between that recheck and the reset is
/// accepted: the ticket is still parked, so no job writes the worktree. If
/// the head is not `shown` after the reset, or cannot be read, the worktree
/// is put back at `head`.
fn move_worktree(
    git: &dyn Git,
    worktree: &Worktree,
    head: &CommitSha,
    shown: &CommitSha,
) -> Result<(), String> {
    let now = git.current_head(worktree).map_err(|e| e.to_string())?;
    if &now != head {
        return Err(format!("the worktree's head moved from {head} to {now}"));
    }
    if git.changed(worktree).map_err(|e| e.to_string())? {
        return Err(format!(
            "the worktree {} has uncommitted changes",
            worktree.path.display()
        ));
    }
    git.reset_keep(worktree, shown).map_err(|e| e.to_string())?;
    // A head that cannot be read after the move is put back like a wrong one;
    // a head that is not the one the move made is someone's commit, and is
    // kept.
    let back = |why: String| match git.reset_keep(worktree, head) {
        Ok(()) => why,
        Err(e) => format!("{why}, and the worktree could not be put back at {head}: {e}"),
    };
    match git.current_head(worktree) {
        Ok(at) if &at == shown => Ok(()),
        Ok(at) => Err(format!(
            "the worktree's head is {at}, not {shown}; it is left there"
        )),
        Err(e) => Err(back(format!("the head was not read after the move: {e}"))),
    }
}
