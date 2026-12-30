//! Lanes held on a host for one repo (repos.md section 5, "Lanes held for
//! a repo"): the holds in effect, the repos with a ticket waiting for a
//! lane, and the lanes held from another repo's ticket.
//!
//! Edit it for: how a hold is read, lent or counted.

use super::*;

/// The lanes held on `host`, by repo: `[hosts.<host>] reserve`, each repo a
/// role set with `yard caps --reserve` taking that value instead. A repo
/// held 0 is left out.
pub(crate) fn reserves(
    store: &Store,
    config: &Config,
    host: &str,
) -> Result<BTreeMap<String, u32>, StoreError> {
    let mut held = config
        .hosts
        .get(host)
        .map(|settings| settings.reserve.clone())
        .unwrap_or_default();
    held.extend(store.reserves(host)?);
    held.retain(|_, lanes| *lanes > 0);
    Ok(held)
}

/// One repo's hold on a host, for `yard status`: the lanes `held` for it
/// and the lanes its tickets take there now (`used`, which may pass `held`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ReserveUse {
    pub(crate) repo: String,
    pub(crate) held: u32,
    pub(crate) used: u32,
}

/// Each hold on `host` with the lanes its repo's tickets in `taking` (the
/// host's tickets taking a lane) use.
pub(crate) fn reserve_use(
    store: &Store,
    config: &Config,
    host: &str,
    taking: &[TicketId],
) -> Result<Vec<ReserveUse>, StoreError> {
    let holds = reserves(store, config, host)?;
    if holds.is_empty() {
        return Ok(Vec::new());
    }
    let mut repos = Vec::new();
    for id in taking {
        repos.push(store.ticket(*id)?.repo);
    }
    Ok(holds
        .into_iter()
        .map(|(repo, held)| {
            let used = repos.iter().filter(|other| **other == repo).count() as u32;
            ReserveUse { repo, held, used }
        })
        .collect())
}

/// The lanes of `host` held from a ticket of `repo`: for each other repo
/// with a ticket waiting for a lane there, what of its hold its tickets in
/// `in_flight` on the host do not take. A hold whose repo has no ticket
/// waiting is lent: it holds nothing.
pub(super) fn held_from(
    store: &Store,
    config: &Config,
    shared: &Shared,
    host: &str,
    repo: &str,
    in_flight: &[(String, Ticket)],
) -> Result<u32, StoreError> {
    let holds = reserves(store, config, host)?;
    if holds.is_empty() {
        return Ok(0);
    }
    let wanted = shared.lock().lane_wanted.clone();
    let wants = |other: &String| wanted.contains(&(host.to_string(), other.clone()));
    Ok(holds
        .iter()
        .filter(|(other, _)| other.as_str() != repo && wants(other))
        .map(|(other, lanes)| {
            // Past the repo's own ceiling on the host its hold is no more
            // use than the ceiling lets it take.
            let ceiling = config.repos.get(other).and_then(|settings| settings.lanes);
            let lanes = ceiling.map_or(*lanes, |most| (*lanes).min(most));
            lanes.saturating_sub(repo_lanes(in_flight, host, other) as u32)
        })
        .sum())
}

impl Dispatcher {
    /// The repos with a ticket in `ordered` (the tickets waiting for a lane
    /// this tick) that could take one, each with a host it could start on:
    /// the host the ticket is held by, placed on or marked for, else every
    /// host that serves its repo, is connected, is of a kind its
    /// `host_for_label` allows, bars it by no mark, can run every step of its pipeline and has the repo under
    /// its own lane ceiling. Only the repos holding lanes on some host are looked at. A ticket
    /// stopped, held or blocked, of a paused repo, or new while its repo's
    /// open ticket PRs are at their limit (and not the fix for its main),
    /// could not start, so it keeps no hold; nor does one with no job started
    /// while work in progress is at `started_limit`.
    ///
    /// Also sets `place_wanted`: the repos with a ticket ready to start, which
    /// the limit keeps their minimum places for.
    pub(super) fn lane_wanted(
        &self,
        ordered: &[(TicketId, Option<String>, LaneKey)],
    ) -> Result<BTreeSet<(String, String)>, StoreError> {
        let mut holding = BTreeSet::new();
        for host in self.config.hosts.keys() {
            holding.extend(reserves(&self.store, &self.config, host)?.into_keys());
        }
        let mut wanted = BTreeSet::new();
        let mut ready = BTreeSet::new();
        if holding.is_empty() {
            return Ok(wanted);
        }
        let started = self.store.started()?;
        let limit = self.config.started_limit;
        let places = wip::Places::count(&self.store, &self.shared, None)?;
        let paused = self.shared.lock().paused_repos.clone();
        let mut full: BTreeMap<String, bool> = BTreeMap::new();
        let mut fits = HashMap::new();
        let in_flight = in_flight(&self.store, &self.config, &self.shared, None)?;
        let awaiting = self.shared.lock().awaiting.clone();
        for (id, held_on, _) in ordered {
            let ticket = self.store.ticket(*id)?;
            if !holding.contains(&ticket.repo)
                || paused.contains_key(&ticket.repo)
                || self
                    .config
                    .repos
                    .get(&ticket.repo)
                    .is_some_and(|repo| repo.access_only)
                || stands_down(&self.store, *id, false)?
            {
                continue;
            }
            if !started.contains(id) && !ticket.fixes_main {
                let at_limit = match full.get(&ticket.repo) {
                    Some(at_limit) => *at_limit,
                    None => {
                        let at_limit =
                            open_prs(&self.store, &self.config, &self.shared, &ticket.repo)?.full();
                        full.insert(ticket.repo.clone(), at_limit);
                        at_limit
                    }
                };
                if at_limit {
                    continue;
                }
            }
            let under_ceiling = |host: &str| {
                self.config
                    .repos
                    .get(&ticket.repo)
                    .and_then(|settings| settings.lanes)
                    .is_none_or(|most| repo_lanes(&in_flight, host, &ticket.repo) < most as usize)
            };
            // A ticket held by a host or placed on one waits there, barred
            // only by its repo's `host_for_label` (launch.rs). Any other, a
            // marked one too, is placed as `placement` places it: on a host
            // it is not barred from that can run a step of every one of its
            // pipeline's entries.
            let placed = match held_on {
                Some(host) => Some(host.clone()),
                None => pinned(&self.store.lane_records(*id)?, &self.config),
            };
            let rule = kinds::kind_rule(&self.config, &ticket);
            let hosts: Vec<String> = match placed {
                Some(host) => {
                    let barred = self.config.hosts.contains_key(&host)
                        && rule
                            .bars_placed(&host, kinds::host_kind(&self.config, &self.shared, &host))
                            .is_some();
                    match barred {
                        true => Vec::new(),
                        false => vec![host],
                    }
                }
                None => {
                    let tiers = self.tiers(&ticket)?;
                    self.config
                        .host_order()
                        .into_iter()
                        .filter(|host| {
                            ticket.host_mark.as_ref().is_none_or(|mark| mark == *host)
                                && connected(&self.config, &self.shared, host)
                                && !awaiting.contains(host.as_str())
                                && serves(&self.config, &self.shared, host, &ticket.repo)
                                && rule.admits(kinds::host_kind(&self.config, &self.shared, host))
                                && mark_bars(&self.config, &self.shared, &ticket, host, false)
                                    .is_none()
                                && self.fit_of(&mut fits, &ticket, tiers, host) == Fit::Fits
                        })
                        .cloned()
                        .collect()
                }
            };
            let at_limit = limit.is_some_and(|limit| places.full(limit))
                && !places.started(*id)
                && !wip::exempt(&self.store, &self.shared, &ticket)?;
            for host in hosts {
                if under_ceiling(&host) {
                    if !places.started(*id) {
                        ready.insert(ticket.repo.clone());
                    }
                    if at_limit {
                        continue;
                    }
                    wanted.insert((host, ticket.repo.clone()));
                }
            }
        }
        self.shared.lock().place_wanted = ready;
        Ok(wanted)
    }
}
