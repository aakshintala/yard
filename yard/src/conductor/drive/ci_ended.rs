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
use crate::store::{CiEnd, Trigger};

/// The set yard judges `snapshot`'s head by, as GitHub shows it.
struct SetRead {
    draft: bool,
    empty: bool,
    pending: bool,
    failed: Vec<String>,
}

fn set_read(settings: &Settings<'_>, mut snapshot: PrSnapshot) -> SetRead {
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
    SetRead {
        draft: pull.draft && snapshot.draft,
        empty: names.is_empty(),
        pending: checks().any(|check| check.state == CheckState::Pending),
        failed,
    }
}

fn record(store: &Store, ticket: &Ticket) -> Result<Facts, StoreError> {
    let events = crate::conductor::event_read::lenient(&store.events(ticket.id)?);
    Ok(Facts::fold(&events))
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
    let set = set_read(&settings, snapshot);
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

/// Look at a ticket with an open `ci_ended` commitment: fire it when yard is
/// not waiting on the head and its checks have ended, or its set is empty,
/// and close it as met when the PR merged first.
pub fn end_unwaited_ci(
    store: &Store,
    config: &Arc<Config>,
    ticket: TicketId,
    read: impl FnOnce(&str, PrNumber) -> Option<PrSnapshot>,
) -> Result<(), StoreError> {
    let ticket = store.ticket(ticket)?;
    let facts = record(store, &ticket)?;
    if facts.merged {
        return store.meet_ci_ends(ticket.id);
    }
    let (Some(pr), Some(_)) = (facts.pr, &facts.pushed) else {
        return Ok(());
    };
    let Some(snapshot) = read(&ticket.repo, pr) else {
        return Ok(());
    };
    match snapshot.state {
        PrState::Open => {}
        PrState::Merged => return store.meet_ci_ends(ticket.id),
        PrState::Closed => return Ok(()),
    }
    if facts.pushed.as_ref() != Some(&snapshot.head) && facts.pushed_all.contains(&snapshot.head) {
        return Ok(());
    }
    let settings = Settings::new(config.clone(), &ticket.repo);
    let head = snapshot.head.clone();
    let set = set_read(&settings, snapshot);
    if !set.empty && (set.pending || waiting(store, config, &ticket, &facts)?) {
        return Ok(());
    }
    let line = match store.ci_end(ticket.id, &head, set.draft)? {
        Some(judged) => judged,
        None => {
            let end = CiEnd {
                head,
                draft: set.draft,
                empty: set.empty,
                failed: set.failed,
                on_main: Vec::new(),
            };
            format!("{}; yard has not judged this head", end.line())
        }
    };
    store.fire_ci_ends(ticket.id, &line)
}

impl Conductor<'_> {
    /// Give yard's verdict on the pushed head to `ci_ended`: `failed` are the
    /// checks that count, `on_main` those main fails too.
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
        if settings.ci_verdict().is_some()
            && let Some(posted) = self.last_verdict(ticket.id, head)?
        {
            on_main = posted.forgiven;
        }
        let pull = settings.pull_requests();
        let end = CiEnd {
            head: head.clone(),
            draft: pull.draft && snapshot.draft,
            empty: pull
                .expected(&settings.required_checks(), snapshot.draft)
                .is_empty(),
            failed,
            on_main,
        };
        Ok(self.store.end_ci(ticket.id, &end)?)
    }
}
