//! CI ending on a ticket's head, for `ticket:<id>:ci_ended`
//! (`docs/design/roles.md`, section 2a). While yard is in its CI wait the
//! commitment is told yard's verdict; else GitHub's results as they stand.
//!
//! Holds: the set a head is judged by, the verdicts a pass gives, the
//! refusal of an add, and the look at a ticket yard is not waiting on.
//!
//! Edit it for: when a `ci_ended` commitment fires or is refused.

use std::sync::Arc;

use super::*;
use crate::conductor::verdict::CI_CONTEXT;
use crate::config::Config;
use crate::ports::github::RunAttempt;
use crate::store::{CiEnd, Trigger};

/// The set yard judges `snapshot`'s head by, as GitHub shows it.
struct SetRead {
    draft: bool,
    empty: bool,
    /// A check has not ended, or still shows the attempt before a rerun yard
    /// asked for.
    pending: bool,
    failed: Vec<String>,
}

fn set_read(settings: &Settings<'_>, facts: &Facts, mut snapshot: PrSnapshot) -> SetRead {
    let pull = settings.pull_requests();
    let required = settings.required_checks();
    let mut names = pull.expected(&required, snapshot.draft).to_vec();
    // yard's own status is its verdict, not a check it waits for.
    names.retain(|name| name != CI_CONTEXT);
    snapshot.expect(&names);
    let checks = || {
        snapshot
            .checks
            .iter()
            .filter(|check| names.contains(&check.name))
    };
    let mut failed: Vec<String> = checks()
        .filter(|check| check.state == CheckState::Failed)
        .map(|check| check.name.clone())
        .collect();
    failed.dedup();
    let reruns: &[RunAttempt] = match facts.rerun.as_ref() == Some(&snapshot.head) {
        true => &facts.rerun_runs,
        false => &[],
    };
    let rerunning = |check: &Check| {
        check.state == CheckState::Failed
            && check.run.is_some_and(|shown| {
                reruns
                    .iter()
                    .any(|asked| asked.run == shown.run && shown.attempt < asked.attempt)
                    || facts
                        .cancelled_runs
                        .iter()
                        .any(|cancelled| cancelled.hides(shown, check.conclusion.as_deref()))
            })
    };
    SetRead {
        draft: pull.draft && snapshot.draft,
        empty: names.is_empty(),
        pending: checks().any(|check| check.state == CheckState::Pending || rerunning(check)),
        failed,
    }
}

fn record(store: &Store, ticket: &Ticket) -> Result<Facts, StoreError> {
    // Every push counts here, so the facts read only as far as the head
    // (`event_read::lenient_facts`) are not enough.
    match store.facts(ticket.id) {
        Err(StoreError::BadEvent { .. } | StoreError::StateNotReady { .. }) => {
            let rows = store.history(ticket.id)?;
            Ok(Facts::fold(&crate::conductor::event_read::lenient(&rows)))
        }
        facts => facts,
    }
}

/// Whether yard is in its CI wait for the ticket: not parked or held, and
/// at a step that waits on or reruns CI, or merges.
fn waiting(
    store: &Store,
    config: &Config,
    ticket: &Ticket,
    facts: &Facts,
) -> Result<bool, StoreError> {
    if store.parked(ticket.id)? || store.held(ticket.id)? {
        return Ok(false);
    }
    Ok(matches!(
        place(config.shape(ticket), facts, None).position,
        Position::Run(Step::WaitCi | Step::RerunCi | Step::Merge)
            | Position::Wait {
                step: Step::WaitCi | Step::RerunCi | Step::Merge,
                ..
            }
    ))
}

/// Refuse an add of `ticket:<id>:ci_ended` whose head has nothing left to
/// wait for. `read` reads the ticket's PR; any other trigger passes, as does
/// a ticket `yard commitment add` refuses itself.
pub fn check_ci_ended_add<E: From<StoreError>>(
    store: &Store,
    config: &Arc<Config>,
    trigger: &str,
    read: impl FnOnce(&str, PrNumber) -> Result<Option<PrSnapshot>, E>,
) -> Result<(), E> {
    let Ok(Trigger::CiEnded(id)) = Trigger::parse(trigger) else {
        return Ok(());
    };
    let ticket = store.ticket(id)?;
    if ticket.state == TicketState::Closed {
        return Ok(());
    }
    let refused = |why: &str| -> E {
        StoreError::Board(format!("ticket:{id}:ci_ended is refused: {why}")).into()
    };
    let settings = Settings::new(config.clone(), &ticket.repo);
    let facts = record(store, &ticket)?;
    let snapshot = match (facts.pr, &facts.pushed) {
        (Some(pr), Some(_)) => read(&ticket.repo, pr)?,
        _ => None,
    };
    // GitHub can show the merge before yard records it.
    if snapshot
        .as_ref()
        .is_some_and(|snapshot| snapshot.state == PrState::Merged)
    {
        return Err(refused(&format!("{id} merged, so no CI wait is left")));
    }
    // No head yet, or GitHub still shows an earlier push: the wait is for
    // the head to come.
    let head = snapshot.filter(|snapshot| {
        facts.pushed.as_ref() == Some(&snapshot.head) || !facts.pushed_all.contains(&snapshot.head)
    });
    let Some(snapshot) = head else {
        let draft = settings.pull_requests().draft_checks.is_empty();
        if settings.required_checks().is_empty() && (draft || !settings.pull_requests().draft) {
            return Err(refused("the repo names no check to wait for"));
        }
        return Ok(());
    };
    let sha = snapshot.head.clone();
    let set = set_read(&settings, &facts, snapshot);
    if set.empty {
        return Err(refused("its head has no check to wait for"));
    }
    let judged = store.ci_end(id, &sha, set.draft)?.is_some();
    let waiting = waiting(store, config, &ticket, &facts)?;
    // A verdict stands unless yard waits on a rerun of the head.
    if (judged && !(waiting && set.pending)) || (!waiting && !set.pending) {
        return Err(refused(
            "the checks on its head have ended already, act on it now",
        ));
    }
    Ok(())
}

/// Look at a ticket with an open `ci_ended` commitment: fire it with what
/// GitHub shows when yard is not waiting on the head and its checks have
/// ended, or its set is empty, and close it as met when the PR merged first.
/// A ticket whose record changed during the read is left to the next look:
/// the head read may no longer be its head.
pub fn end_unwaited_ci(
    store: &Store,
    config: &Arc<Config>,
    ticket: TicketId,
    read: impl FnOnce(&str, PrNumber) -> Option<PrSnapshot>,
) -> Result<(), StoreError> {
    let last_event = || -> Result<i64, StoreError> {
        match store.kept(ticket) {
            Ok(kept) => Ok(kept.seq),
            Err(StoreError::StateNotReady { .. }) => Ok(store
                .last_events(ticket, 1)?
                .last()
                .map_or(0, |row| row.seq)),
            Err(error) => Err(error),
        }
    };
    let before = last_event()?;
    let seen = store.ticket(ticket)?;
    let facts = record(store, &seen)?;
    if facts.merged {
        return store.meet_ci_ends(ticket);
    }
    let (Some(pr), Some(_)) = (facts.pr, &facts.pushed) else {
        return Ok(());
    };
    let Some(snapshot) = read(&seen.repo, pr) else {
        return Ok(());
    };
    store.joined(|| {
        if last_event()? != before {
            return Ok(());
        }
        let ticket = store.ticket(ticket)?;
        end_read_ci(store, config, &ticket, &facts, snapshot)
    })
}

/// Whether what `ticket` waits on at GitHub is over, for one whose host sleeps
/// and so has no pass to ask: its PR is no longer open, its checks have ended
/// or one of them failed, or, with `any_read`, GitHub answered at all. A
/// ticket with no PR waits on nothing `read` could show.
pub fn github_wait_over(
    store: &Store,
    config: &Arc<Config>,
    ticket: TicketId,
    any_read: bool,
    read: impl FnOnce(&str, PrNumber) -> Option<PrSnapshot>,
) -> Result<bool, StoreError> {
    let ticket = store.ticket(ticket)?;
    let facts = record(store, &ticket)?;
    let Some(pr) = facts.pr else {
        return Ok(true);
    };
    let Some(snapshot) = read(&ticket.repo, pr) else {
        return Ok(false);
    };
    if any_read || snapshot.state != PrState::Open {
        return Ok(true);
    }
    let set = set_read(
        &Settings::new(config.clone(), &ticket.repo),
        &facts,
        snapshot,
    );
    // A failure shown while a rerun is under way may be the old one.
    let rerun = facts.rerun.is_some() || !facts.cancelled_runs.is_empty();
    Ok(!set.pending || (!set.failed.is_empty() && !rerun))
}

/// [`end_unwaited_ci`] once the PR is read, in the transaction that found
/// `facts` still current.
fn end_read_ci(
    store: &Store,
    config: &Arc<Config>,
    ticket: &Ticket,
    facts: &Facts,
    snapshot: PrSnapshot,
) -> Result<(), StoreError> {
    match snapshot.state {
        PrState::Open | PrState::Closed => {}
        PrState::Merged => return store.meet_ci_ends(ticket.id),
    }
    if facts.pushed.as_ref() != Some(&snapshot.head) && facts.pushed_all.contains(&snapshot.head) {
        return Ok(());
    }
    let settings = Settings::new(config.clone(), &ticket.repo);
    let head = snapshot.head.clone();
    let set = set_read(&settings, facts, snapshot);
    if !set.empty && (set.pending || waiting(store, config, ticket, facts)?) {
        return Ok(());
    }
    // Never a verdict yard gave before: a rerun may have changed the result.
    let end = CiEnd {
        head,
        draft: set.draft,
        empty: set.empty,
        failed: set.failed,
        on_main: Vec::new(),
    };
    let line = format!("{}; yard has not judged this head", end.line());
    store.fire_ci_ends(ticket.id, &line)
}

impl Conductor<'_> {
    /// Give yard's verdict on the pushed head to `ci_ended`: `failed` are the
    /// checks that count, `on_main` those main fails too. A head with a check
    /// still to end gets none yet: a failure sends the ticket on before the
    /// rest end, and the dispatcher tells the whole result once they have.
    pub(super) fn ci_end(
        &self,
        ticket: &Ticket,
        facts: &Facts,
        pr: Option<&PrRead>,
        failed: Vec<String>,
        mut on_main: Vec<String>,
    ) -> Result<(), ConductorError> {
        let (Some(PrRead::Ready(snapshot)), Some(head)) = (pr, &facts.pushed) else {
            return Ok(());
        };
        let settings = self.settings();
        let set = set_read(&settings, facts, snapshot.clone());
        let (_, _, stale) = failed_checks(facts, &snapshot.checks);
        if set.pending || stale {
            return Ok(());
        }
        if settings.ci_verdict().is_some()
            && let Some(posted) = self.last_verdict(ticket.id, head)?
        {
            on_main = posted.forgiven;
        }
        let end = CiEnd {
            head: head.clone(),
            draft: set.draft,
            empty: set.empty,
            failed,
            on_main,
        };
        Ok(self.store.end_ci(ticket.id, &end)?)
    }
}
