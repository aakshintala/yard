//! A share of a repo's lanes for some of its milestones (`docs/design/order.md`,
//! section 3, "A share of lanes for some milestones"): the rule that says which
//! ticket goes next, a count of the lanes each sharing repo holds, and the ready
//! list in the order the two give. [`next`] and [`Queue`] read no store and take
//! no lock.

use super::*;
use crate::store::Effective;

/// What a repo with a share holds now.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Share {
    /// The milestones the share is for, as the config names them.
    pub(crate) milestones: Vec<String>,
    pub(crate) percent: u32,
    /// The lanes the set's tickets hold.
    pub(crate) set: usize,
    /// The lanes all of the repo's tickets hold.
    pub(crate) all: usize,
}

impl Share {
    /// Whether the set holds less than its share: with no lane held it does
    /// not, so the other milestones go first.
    fn set_turn(&self) -> bool {
        self.set * 100 < self.percent as usize * self.all
    }
}

/// One ticket still to be placed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Place {
    pub(crate) id: TicketId,
    pub(crate) repo: String,
    /// Its effective milestone is one the share is for.
    pub(crate) in_set: bool,
    pub(crate) bug: bool,
    /// The share may move it: it is no red main's fix, not `urgent`, not
    /// leading as started, and marked for no host.
    pub(crate) movable: bool,
    /// Where it stands in the order with no share.
    pub(crate) at: usize,
}

/// Which of `left` takes its first place. A ticket the share may not move, or
/// one of a repo with no share, takes its own. Otherwise the place goes to the
/// first of that repo's movable tickets: the set's before the others' while the
/// set holds less than its share, else after them; in the set, bugs first; then
/// the order with no share.
pub(crate) fn next(left: &[Place], shares: &BTreeMap<String, Share>) -> Option<usize> {
    let first = left.first()?;
    let Some(share) = shares.get(&first.repo).filter(|_| first.movable) else {
        return Some(0);
    };
    let turn = share.set_turn();
    left.iter()
        .enumerate()
        .filter(|(_, place)| place.movable && place.repo == first.repo)
        .min_by_key(|(_, place)| (place.in_set != turn, place.in_set && !place.bug, place.at))
        .map(|(index, _)| index)
}

/// The tickets still to be placed, taken one at a time. A repo's tickets only
/// swap among the places its movable tickets hold, so between repos the order
/// is as with no share.
#[derive(Debug, Default)]
pub(crate) struct Queue {
    left: Vec<Place>,
    /// The ticket [`Queue::pick`] gave last, until it is let in.
    picked: Option<usize>,
    /// The first place belonging to the picked ticket's repo.
    place: usize,
}

impl Queue {
    /// `left` in the order with no share.
    pub(crate) fn new(left: Vec<Place>) -> Queue {
        Queue {
            left,
            picked: None,
            place: 0,
        }
    }

    /// The next ticket to try. The one given before, unless [`Queue::let_in`]
    /// followed, is passed over: it leaves, and its repo's other tickets may
    /// still take the place it was tried for.
    pub(crate) fn pick(&mut self, shares: &BTreeMap<String, Share>) -> Option<TicketId> {
        if let Some(passed) = self.picked.take() {
            self.left.remove(passed);
        }
        self.picked = next(&self.left, shares);
        self.picked.map(|index| self.left[index].id)
    }

    /// Pick a repo with the fewest lanes, without passing a ticket protected
    /// from reordering. Equal counts go to the lowest-id repo head.
    pub(crate) fn pick_fair(
        &mut self,
        shares: &BTreeMap<String, Share>,
        lanes: &BTreeMap<String, usize>,
    ) -> Option<TicketId> {
        if let Some(passed) = self.picked.take() {
            self.left.remove(passed);
        }
        let first = self.left.first()?;
        let at = if !first.movable {
            0
        } else {
            let mut seen = BTreeSet::new();
            self.left
                .iter()
                .take_while(|place| place.movable)
                .enumerate()
                .filter(|(_, place)| seen.insert(&place.repo))
                .min_by_key(|(_, place)| (lanes.get(&place.repo).copied().unwrap_or(0), place.id))
                .map(|(at, _)| at)?
        };
        self.place = at;
        self.picked = next(&self.left[at..], shares).map(|index| at + index);
        self.picked.map(|index| self.left[index].id)
    }

    /// The ticket last given takes its repo's first place; the one that stood
    /// there moves to where that ticket was.
    pub(crate) fn let_in(&mut self) {
        if let Some(index) = self.picked.take() {
            self.left.swap(self.place, index);
            self.left.remove(self.place);
        }
        self.place = 0;
    }
}

/// The lanes of each repo with a share, over all hosts, as the lane cap counts
/// them, and which tickets are in a set.
#[derive(Debug, Default)]
pub(crate) struct Shares {
    pub(crate) repos: BTreeMap<String, Share>,
    in_set: BTreeSet<TicketId>,
    /// The tickets already counted as holding a lane.
    counted: BTreeSet<TicketId>,
}

impl Shares {
    /// Count the claims in `store`, with `running` and `resumed` as yardd
    /// holds them; both empty when no yardd runs. With no share in `config`,
    /// nothing is read.
    pub(crate) fn count(
        store: &Store,
        config: &Config,
        running: &BTreeSet<TicketId>,
        resumed: &BTreeSet<TicketId>,
    ) -> Result<Shares, StoreError> {
        let mut shares = Shares::default();
        for (name, repo) in &config.repos {
            if repo.share_percent > 0 && !repo.share_milestones.is_empty() {
                let share = Share {
                    milestones: repo.share_milestones.clone(),
                    percent: repo.share_percent,
                    ..Share::default()
                };
                shares.repos.insert(name.clone(), share);
            }
        }
        if shares.repos.is_empty() {
            return Ok(shares);
        }
        let order = store.milestone_order()?;
        for (id, position) in store.effective_milestones()? {
            let repo = store.ticket(id)?.repo;
            let name = order.get(&repo).and_then(|names| names.get(position));
            if let (Some(share), Some(name)) = (shares.repos.get(&repo), name)
                && share.milestones.contains(name)
            {
                shares.in_set.insert(id);
            }
        }
        let mut held = Vec::new();
        for host in config.hosts.keys() {
            held.extend(store.held_by(&holder(host))?);
        }
        for id in admits::lanes_in_use(store, &held, running, resumed, None)?.taking {
            let repo = store.ticket(id)?.repo;
            shares.take(id, &repo);
        }
        Ok(shares)
    }

    /// `id`, of `repo`, holds a lane: it is counted once.
    pub(crate) fn take(&mut self, id: TicketId, repo: &str) {
        if let Some(share) = self.repos.get_mut(repo)
            && self.counted.insert(id)
        {
            share.all += 1;
            share.set += usize::from(self.in_set.contains(&id));
        }
    }

    /// `ticket` as a place in the order: `movable` as its lane key says,
    /// `at` its place with no share.
    pub(crate) fn place(&self, ticket: &Ticket, movable: bool, at: usize) -> Place {
        Place {
            id: ticket.id,
            repo: ticket.repo.clone(),
            in_set: self.in_set.contains(&ticket.id),
            bug: ticket.kind == TicketKind::Bug,
            movable,
            at,
        }
    }

    /// `ready`, the ready list, in the order lanes would go to it: each ticket
    /// listed takes a lane and none ends. A ticket with a close asked for
    /// keeps its place and takes none. Hosts are not read.
    pub(crate) fn ready_list(
        mut self,
        store: &Store,
        config: &Config,
        ready: Vec<(Ticket, Effective)>,
        shared: Option<&Shared>,
    ) -> Result<Vec<(Ticket, Effective)>, StoreError> {
        let closing: BTreeSet<TicketId> = store.close_requested()?.into_iter().collect();
        let waiting = ready.iter().map(|(ticket, _)| (ticket.id, None)).collect();
        let keys: BTreeMap<TicketId, LaneKey> =
            launch::lane_keys(store, config, shared, waiting, &ready)?
                .into_iter()
                .map(|(id, _, key)| (id, key))
                .collect();
        let mut ranked = Vec::with_capacity(ready.len());
        for (ticket, _) in &ready {
            let id = ticket.id;
            let key = keys[&id];
            let age = key.slot_wait_age;
            ranked.push((ticket, key, age));
        }
        // Ready's ordinary order is already authoritative. Only promote
        // long waiters; do not reorder the protected and ordinary groups.
        ranked.sort_by_key(|(_, key, age)| launch::wait_group(key, *age));
        let places = ranked
            .into_iter()
            .enumerate()
            .map(|(at, (ticket, key, age))| {
                self.place(
                    ticket,
                    key.share_may_move() && !closing.contains(&ticket.id) && age.is_none(),
                    at,
                )
            })
            .collect();
        let mut queue = Queue::new(places);
        let mut by_id: BTreeMap<TicketId, (Ticket, Effective)> =
            ready.into_iter().map(|entry| (entry.0.id, entry)).collect();
        let mut ordered = Vec::new();
        while let Some(id) = queue.pick(&self.repos) {
            queue.let_in();
            if let Some(entry) = by_id.remove(&id) {
                if !closing.contains(&id) {
                    self.take(id, &entry.0.repo);
                }
                ordered.push(entry);
            }
        }
        Ok(ordered)
    }
}

#[cfg(test)]
mod tests;
