//! The global limit on tickets in progress (`started_limit`) and each
//! repo's minimum places under it (order.md section 3, Work in progress
//! limits new starts).
//!
//! Edit it for: who the limit holds, or what it counts.

use super::*;

/// What the limit counts now, and the tickets it never holds.
pub(super) struct Places {
    /// Tickets whose first job has started: never held.
    started: BTreeSet<TicketId>,
    /// The tickets in progress, each with its repo.
    taken: BTreeMap<TicketId, String>,
}

impl Places {
    /// The tickets in progress: those whose first job has started and that
    /// have not merged, closed or parked, and those admitted into a pass that
    /// has recorded no job yet. The second set keeps one tick from passing
    /// the limit; its place frees when the pass returns with no job started.
    /// `except` is the ticket being judged.
    pub(super) fn count(
        store: &Store,
        shared: &Shared,
        except: Option<TicketId>,
    ) -> Result<Places, StoreError> {
        let parked: BTreeSet<TicketId> = store.parks()?.iter().map(|park| park.ticket).collect();
        let mut started = BTreeSet::new();
        let mut taken = BTreeMap::new();
        for (id, repo, merged) in store.job_started()? {
            started.insert(id);
            if !merged && !parked.contains(&id) {
                taken.insert(id, repo);
            }
        }
        let closing = store.close_requested()?;
        let running = shared.lock().running.clone();
        for id in running {
            if Some(id) == except
                || started.contains(&id)
                || parked.contains(&id)
                || closing.contains(&id)
            {
                continue;
            }
            let ticket = store.ticket(id)?;
            if ticket.state == TicketState::Open {
                taken.insert(id, ticket.repo);
            }
        }
        Ok(Places { started, taken })
    }

    pub(super) fn full(&self, limit: u32) -> bool {
        self.taken.len() >= limit as usize
    }

    pub(super) fn started(&self, id: TicketId) -> bool {
        self.started.contains(&id)
    }

    fn of(&self, repo: &str) -> usize {
        self.taken.values().filter(|other| *other == repo).count()
    }
}

/// Whether `ticket` starts whatever the count: effective-urgent, or the fix
/// for a red main.
pub(super) fn exempt(store: &Store, shared: &Shared, ticket: &Ticket) -> Result<bool, StoreError> {
    if ticket.fixes_main && shared.lock().red.contains(&ticket.repo) {
        return Ok(true);
    }
    let priorities = store.effective_priorities()?;
    Ok(priorities
        .get(&ticket.id)
        .is_some_and(|effective| effective.level == crate::types::Priority::Urgent))
}

/// The refusal when `started_limit` holds `ticket`: it has started no job,
/// and the count is at the limit, or the free places are owed to other repos
/// with a ticket ready to start and further below their minimum than its own.
pub(super) fn held(
    store: &Store,
    config: &Config,
    shared: &Shared,
    ticket: &Ticket,
) -> Result<Option<Refusal>, StoreError> {
    let Some(limit) = config.started_limit else {
        return Ok(None);
    };
    let places = Places::count(store, shared, Some(ticket.id))?;
    if places.started(ticket.id) || exempt(store, shared, ticket)? {
        return Ok(None);
    }
    let count = places.taken.len();
    let mut owed = 0;
    if !places.full(limit) {
        // A repo's minimum: what the hosts' lane reserves for it add up to.
        let mut minimums: BTreeMap<String, usize> = BTreeMap::new();
        for host in config.hosts.keys() {
            for (repo, lanes) in reserves(store, config, host)? {
                *minimums.entry(repo).or_default() += lanes as usize;
            }
        }
        let short = |repo: &str| {
            let minimum = minimums.get(repo).copied().unwrap_or(0);
            minimum.saturating_sub(places.of(repo))
        };
        // Only what another repo is short beyond this one's own shortfall is
        // kept from it, so the repo furthest below is never held by this.
        let own = short(&ticket.repo);
        let wanted = shared.lock().place_wanted.clone();
        owed = wanted
            .iter()
            .filter(|repo| **repo != ticket.repo)
            .map(|repo| short(repo).saturating_sub(own))
            .sum();
        if count + owed < limit as usize {
            return Ok(None);
        }
    }
    Ok(Some(Refusal::StartedLimit { count, limit, owed }))
}
