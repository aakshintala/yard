//! The order builds of one host take its free slots in: each take's place in
//! it, each ticket's place across its jobs, and the first wait among the
//! builds the other rules rank equal.

use super::*;
use crate::service::slot::MARK;
use crate::types::Priority;

/// How long a yardd check's first wait is kept for its retry.
const WAIT_KEPT: Duration = Duration::from_secs(24 * 3600);
/// How long a `yard slot run`'s job keeps its place with no ask (D-1509-1).
const PLACE_KEPT: Duration = Duration::from_secs(300);
/// How long past its next expected ask a yardd check keeps its rank
/// (D-1509-1).
pub(super) const AWAY_PAST: Duration = Duration::from_secs(30);

/// A take's place in the order, kept until its key gets a slot: for a `yard
/// slot run`, until its guard claims the slot.
pub(super) struct Place {
    /// When it first began to wait, on the slots' clock. A run may rank by an
    /// older wait of its job ([`Taken::turn`]).
    began: Duration,
    /// Its number among the places made: of two runs, which came first.
    arrival: u64,
    /// When it last stopped asking; read only while it is not waiting.
    left: Duration,
    /// Another run of its job got a slot since it last asked: the place is
    /// its own still, if it lives and asks again, and no other run's.
    spent: bool,
    /// A yardd check whose wait ran out: its need, and until when a slot it
    /// would get stays free for it.
    away: Option<(Need, Duration)>,
    ticket: Option<TicketId>,
    /// Its ticket's place ended since it began: it keeps its own rank, but
    /// the time it began starts no new place of the ticket.
    stale: bool,
}

/// A ticket's place: its first unserved ask, whichever job or check made it,
/// until one of its guards claims a slot or it parks, is unparked or closes
/// (D-2218-1). A merge or host check's slot does not end it: the check may be
/// discarded and started again, so the ticket keeps it until it leaves the
/// merge step. No clock ends it. While the ticket asks for nothing a slot is
/// kept for it only by the rules of `slots/kept.rs`.
pub(super) struct TicketPlace {
    pub(super) began: Duration,
    /// Whether an actual slot ask established this place, rather than a
    /// waiting ticket's attempt to keep a slot after a restart.
    asked: bool,
    /// [`HoldLedger::stops`] when it was made: the place is over once that
    /// changes.
    stops: i64,
    /// A merge or host check took a slot and the ticket has not asked since.
    granted: bool,
    /// [`HoldLedger::left_merge`] at the last merge or host check's ask.
    left_merge: i64,
}

/// The job of a `yard slot run`'s key; `None` for a yardd check's.
fn job_of(key: &str) -> Option<&str> {
    key.split_once(MARK).map(|(job, _)| job)
}

/// Whether the rules of [`Taken::held`] and [`Taken::fits`] give a slot to
/// `a` before `b`, whichever waited longer.
pub(super) fn goes_before(a: &Need, b: &Need) -> bool {
    if a.fix != b.fix {
        return a.fix;
    }
    if a.fix {
        return false;
    }
    let (a_urgent, b_urgent) = (a.level == Priority::Urgent, b.level == Priority::Urgent);
    if a_urgent != b_urgent {
        return a_urgent;
    }
    if a_urgent {
        return false;
    }
    (a.first && !b.first && (a.marked || !b.marked))
        || (a.marked && !b.marked && !b_urgent && a.level <= b.level)
}

impl BuildSlots {
    /// Running and queued build needs, including a check whose bounded ask
    /// ended but whose place is still kept for its retry. A snapshot only:
    /// dispatcher placement must not keep an otherwise usable slot empty.
    pub(crate) fn work_needs(&self) -> Vec<Need> {
        let taken = self.lock();
        let now = taken.monotonic();
        taken
            .keys
            .values()
            .chain(taken.waiting.values())
            .chain(taken.tests.needs())
            .cloned()
            .chain(taken.places.values().filter_map(|place| {
                place
                    .away
                    .as_ref()
                    .filter(|(_, until)| *until > now)
                    .map(|(need, _)| need.clone())
            }))
            .collect()
    }

    /// Elapsed time of a ticket's still-valid first unserved slot ask.
    /// A missing place is distinct from a new wait: callers can fall back to
    /// the persisted active wait after yardd restarts.
    pub fn ticket_wait_age(&self, ticket: TicketId) -> Option<Duration> {
        let stops = self
            .ledger
            .get()
            .and_then(|(_, ledger)| ledger.stops(ticket));
        let mut taken = self.lock();
        taken.end_stopped_place(ticket, stops);
        let place = taken.tickets.get(&ticket)?;
        (place.asked && !place.granted).then(|| taken.monotonic().saturating_sub(place.began))
    }

    /// Give `ticket`, moved here after waiting `age` on another host, a place
    /// of that age.
    pub fn carry_ticket_place(&self, ticket: TicketId, age: Duration) {
        let stops = self
            .ledger
            .get()
            .and_then(|(_, ledger)| ledger.stops(ticket));
        let mut taken = self.lock();
        let place = TicketPlace {
            began: taken.monotonic().saturating_sub(age),
            asked: true,
            stops: stops.unwrap_or(0),
            granted: false,
            left_merge: 0,
        };
        taken.tickets.insert(ticket, place);
    }

    /// `ticket` moved off this host: its place here is over.
    pub fn forget_ticket_place(&self, ticket: TicketId) {
        let mut taken = self.lock();
        taken.unkeep(ticket);
        taken.end_ticket_place(ticket);
    }

    /// The tickets that wait for a slot here, and how many builds with no
    /// ticket do.
    pub fn waiting_tickets(&self) -> (BTreeSet<TicketId>, usize) {
        let placed: Vec<TicketId> = self.lock().tickets.keys().copied().collect();
        let stops: Vec<(TicketId, Option<i64>)> = placed
            .into_iter()
            .map(|id| {
                let ledger = self.ledger.get();
                (id, ledger.and_then(|(_, ledger)| ledger.stops(id)))
            })
            .collect();
        let mut taken = self.lock();
        for (id, stops) in stops {
            taken.end_stopped_place(id, stops);
        }
        // A granted place is kept for its order; its ticket waits for nothing.
        let mut tickets: BTreeSet<TicketId> = taken
            .tickets
            .iter()
            .filter(|(_, place)| !place.granted)
            .map(|(id, _)| *id)
            .collect();
        let mut others = 0;
        for need in taken.waiting.values() {
            match need.ticket {
                Some(ticket) => {
                    tickets.insert(ticket);
                }
                None => others += 1,
            }
        }
        (tickets, others)
    }

    /// Take the stopped job's `key` out of the queue for good: a wait for it
    /// ends now with no slot, the place it kept is given up, so the builds
    /// behind it move up in their order, and a later ask for it is refused.
    pub(crate) fn withdraw(&self, key: &str) {
        let mut taken = self.lock();
        taken.withdrawn.insert(key.to_string());
        taken.disk_waiting.remove(key);
        taken.places.remove(key);
        self.end_holds(&mut taken);
        self.changed.notify_all();
    }
}

impl Taken {
    /// `key` starts to wait at `now`, in the place it has or a new one.
    /// `stops` is its ticket's [`HoldLedger::stops`], when it could be read.
    pub(super) fn arrive(
        &mut self,
        key: &str,
        need: &Need,
        stops: Option<i64>,
        left_merge: Option<i64>,
        now: Duration,
    ) {
        if let Some(ticket) = need.ticket {
            self.end_left_place(ticket, need.first, left_merge);
        }
        let recent = |place: &Place| now.saturating_sub(place.left) < PLACE_KEPT;
        // A job's place lasts while any run of the job asks.
        let asking: BTreeSet<String> = self
            .places
            .iter()
            .filter(|(other, place)| self.present(other) || recent(place))
            .filter_map(|(other, _)| job_of(other).map(str::to_string))
            .collect();
        let (waiting, unclaimed) = (&self.waiting, &self.unclaimed);
        self.places.retain(|other, place| {
            waiting.contains_key(other)
                || unclaimed.contains_key(other)
                || match job_of(other) {
                    Some(_) if place.spent => recent(place),
                    Some(job) => asking.contains(job),
                    None => now.saturating_sub(place.left) < WAIT_KEPT,
                }
        });
        self.arrivals += 1;
        let arrival = self.arrivals;
        let place = self.places.entry(key.to_string()).or_insert(Place {
            began: now,
            arrival,
            left: now,
            spent: false,
            away: None,
            ticket: need.ticket,
            stale: false,
        });
        place.spent = false;
        place.away = None;
        if let Some(ticket) = need.ticket {
            self.end_stopped_place(ticket, stops);
            let began = match self.places.get(key) {
                Some(place) if !place.stale => place.began,
                _ => now,
            };
            let ticket_place = self.tickets.entry(ticket).or_insert(TicketPlace {
                began,
                asked: true,
                stops: stops.unwrap_or(0),
                granted: false,
                left_merge: 0,
            });
            ticket_place.asked = true;
            ticket_place.granted = false;
            ticket_place.left_merge = left_merge.unwrap_or(ticket_place.left_merge);
        }
    }

    /// When `ticket`, which asks for nothing itself, began to wait: its place,
    /// or a new one from `now` when it has none.
    pub(super) fn place_of(
        &mut self,
        ticket: TicketId,
        first: bool,
        stops: Option<i64>,
        left_merge: Option<i64>,
        now: Duration,
    ) -> Duration {
        self.end_left_place(ticket, first, left_merge);
        self.end_stopped_place(ticket, stops);
        let place = self.tickets.entry(ticket).or_insert(TicketPlace {
            began: now,
            asked: false,
            stops: stops.unwrap_or(0),
            granted: false,
            left_merge: left_merge.unwrap_or(0),
        });
        place.began
    }

    /// End the place a merge or host check was served in once its ticket has
    /// left the merge step: it asks for another build, or `left_merge` says so.
    fn end_left_place(&mut self, ticket: TicketId, first: bool, left_merge: Option<i64>) {
        let left = |place: &TicketPlace| {
            place.granted && (!first || left_merge.is_some_and(|left| left != place.left_merge))
        };
        if self.tickets.get(&ticket).is_some_and(left) {
            self.end_ticket_place(ticket);
        }
    }

    /// End `ticket`'s place when it was stopped or released since it was made.
    pub(super) fn end_stopped_place(&mut self, ticket: TicketId, stops: Option<i64>) {
        let place = self.tickets.get(&ticket);
        if stops.is_some_and(|stops| place.is_some_and(|place| place.stops != stops)) {
            self.end_ticket_place(ticket);
        }
    }

    /// `ticket`'s place is over. The places its runs and checks still have
    /// begin no new one with the time they began.
    fn end_ticket_place(&mut self, ticket: TicketId) {
        self.tickets.remove(&ticket);
        for place in self.places.values_mut() {
            if place.ticket == Some(ticket) {
                place.stale = true;
            }
        }
    }

    /// Whether the run under `key` waits for a slot, or has one its guard
    /// has not claimed.
    fn present(&self, key: &str) -> bool {
        self.waiting.contains_key(key) || self.unclaimed.contains_key(key)
    }

    /// The wait `key` ranks by. The first present take of a job or ticket
    /// ranks by the oldest unserved wait of the ticket, and of the job's runs
    /// that are not present; any other by its own. Read anew each time and
    /// never moved from one run to another: yardd cannot tell a run that is
    /// over from one that is late to ask, and a late one that asks again has
    /// its place as before.
    pub(super) fn turn(&self, key: &str) -> Option<Duration> {
        let own = self.places.get(key)?;
        let job = job_of(key);
        let mut oldest = own.began;
        if let Some(place) = own.ticket.and_then(|ticket| self.tickets.get(&ticket)) {
            oldest = oldest.min(place.began);
        }
        for (other, place) in &self.places {
            let of_job = job.is_some() && job_of(other) == job;
            let of_ticket = own.ticket.is_some() && place.ticket == own.ticket;
            if other == key || !(of_job || of_ticket) {
                continue;
            }
            if self.present(other) {
                if place.arrival < own.arrival {
                    return Some(own.began);
                }
            } else if of_job && !place.spent {
                oldest = oldest.min(place.began);
            }
        }
        Some(oldest)
    }

    /// `key`'s ask ended at `now` with no slot. A yardd check, which asks
    /// again on its next pass, keeps its rank a while.
    pub(super) fn unserved(&mut self, key: &str, need: &Need, now: Duration) {
        // A key freed while it waited has ended and has no place.
        if let Some(place) = self.places.get_mut(key) {
            place.left = now;
            if need.claim_within.is_none() {
                let until = now + Duration::from_secs(need.retry_secs) + AWAY_PAST;
                place.away = Some((need.clone(), until));
            }
        }
    }

    /// `key` got its slot at `now`. A check's place ends, and so does its
    /// ticket's unless it is a merge or host check (`first`); a run's when its
    /// guard claims the slot ([`Taken::claimed`]).
    pub(super) fn served(&mut self, key: &str, first: bool, now: Duration) {
        if job_of(key).is_none() {
            // A check has no guard: its grant is its claim.
            if let Some(ticket) = self.places.remove(key).and_then(|place| place.ticket) {
                self.unkeep(ticket);
                match self.tickets.get_mut(&ticket) {
                    Some(place) if first => place.granted = true,
                    _ => self.end_ticket_place(ticket),
                }
            }
        } else if let Some(place) = self.places.get_mut(key) {
            place.left = now;
        }
    }

    /// The guard of the run under `key` first claimed its slot: the job's place
    /// ends. A run of the job that is late to ask keeps it for itself alone.
    pub(super) fn claimed(&mut self, key: &str) {
        let turn = self.turn(key);
        if let Some(ticket) = self.keys.get(key).and_then(|need| need.ticket) {
            self.unkeep(ticket);
            self.end_ticket_place(ticket);
        }
        let (Some(job), Some(turn)) = (job_of(key), turn) else {
            return;
        };
        let Some(own) = self.places.remove(key) else {
            return;
        };
        let (waiting, unclaimed) = (&self.waiting, &self.unclaimed);
        for (other, place) in &mut self.places {
            let present = waiting.contains_key(other) || unclaimed.contains_key(other);
            if job_of(other) == Some(job) && !present && !place.spent {
                place.spent = true;
                // Only a run before this one had the place it was served by.
                if place.arrival < own.arrival {
                    place.began = place.began.min(turn);
                }
            }
        }
    }

    /// `key` ended, was stopped or gave its slot back at `now`. A check waits
    /// no longer; a run whose guard never claimed the slot was not served.
    pub(super) fn ended(&mut self, key: &str, now: Duration) {
        if job_of(key).is_none() {
            self.places.remove(key);
        } else if self.keys.contains_key(key)
            && let Some(place) = self.places.get_mut(key)
        {
            place.left = now;
        }
    }

    pub(super) fn absent_until(&self, ticket: TicketId, cap: u32) -> Option<Duration> {
        self.places
            .values()
            .filter(|place| place.ticket == Some(ticket))
            .filter_map(|place| place.away.as_ref())
            .filter(|(need, _)| self.held(cap, need).is_none())
            .map(|(_, until)| *until)
            .max()
    }

    /// The absent checks a slot is kept for at `now`, with their needs.
    pub(super) fn absent(&self, now: Duration) -> impl Iterator<Item = (&String, &Need)> {
        self.places.iter().filter_map(move |(key, place)| {
            let (need, until) = place.away.as_ref()?;
            (now < *until && self.protects(need.ticket, now)).then_some((key, need))
        })
    }

    /// Rank the absent check under `key` by its fix status and mark as read
    /// again; whether either changed.
    pub(super) fn refresh_absent(&mut self, key: &str, fix: bool, mark: Mark) -> bool {
        let Some((need, _)) = self
            .places
            .get_mut(key)
            .and_then(|place| place.away.as_mut())
        else {
            return false;
        };
        let (marked, level) = mark.unwrap_or((need.marked, need.level));
        let changed = (need.fix, need.marked, need.level) != (fix, marked, level);
        (need.fix, need.marked, need.level) = (fix, marked, level);
        changed
    }

    /// Why `key`'s build may not take a free slot now: a rule of
    /// [`Taken::held`], or else the slot is for a build ahead of it that the
    /// host fits: among equals one that began to wait first, an absent check
    /// of a higher rank, or a waiting ticket whose turn it is
    /// ([`Taken::seeking`]).
    pub(super) fn held_in_turn(
        &self,
        cap: u32,
        key: &str,
        need: &Need,
        now: Duration,
    ) -> Option<Decision> {
        // A key with no place is held by the rules of `held` alone.
        let Some(began) = self.turn(key) else {
            return self.held_decision(cap, need);
        };
        self.held_behind(cap, Some(key), need, began, now)
    }

    /// [`Taken::held_in_turn`] for a build that waits since `began`: `key`'s,
    /// or with no key a waiting ticket's that asks for nothing itself.
    pub(super) fn held_behind(
        &self,
        cap: u32,
        key: Option<&str>,
        need: &Need,
        began: Duration,
        now: Duration,
    ) -> Option<Decision> {
        if let Some(why) = self.held_decision(cap, need) {
            return Some(why);
        }
        let mut ahead: Vec<(&Need, Duration, Option<Hold>)> = self
            .places
            .iter()
            .filter(|(other, place)| match key {
                Some(key) => other.as_str() != key,
                None => place.ticket != need.ticket,
            })
            .filter_map(|(other, place)| {
                let (waits, absent_until) = match self.waiting.get(other) {
                    Some(waits) => (waits, None),
                    None => match &place.away {
                        Some((waits, until))
                            if now < *until && self.protects(waits.ticket, now) =>
                        {
                            (waits, Some(*until))
                        }
                        _ => return None,
                    },
                };
                // A waiting build of a higher rank is what `held` looks at.
                let turn = self.turn(other)?;
                let first = match goes_before(waits, need) {
                    true => absent_until.is_some(),
                    false => !goes_before(need, waits) && turn < began,
                };
                let hold = absent_until.and_then(|until| {
                    waits.ticket.map(|ticket| Hold {
                        ticket,
                        rule: Rule::AbsentCheck,
                        until,
                        retry: waits.retry_secs,
                    })
                });
                (first && self.held(cap, waits).is_none()).then_some((waits, turn, hold))
            })
            .chain(self.seeking(cap, need, began, now).map(|(waits, began)| {
                let hold = waits.ticket.map(|ticket| Hold {
                    ticket,
                    rule: Rule::Seeker,
                    until: self.seekers[&ticket].until,
                    retry: waits.retry_secs,
                });
                (waits, began, hold)
            }))
            .collect();
        ahead.sort_by_key(|(waits, began, _)| {
            let tier = if waits.fix {
                0
            } else if waits.level == Priority::Urgent {
                1
            } else if waits.first {
                2
            } else {
                3
            };
            (tier, *began)
        });
        // Each build ahead that fits beside those before it has a slot kept.
        let mut kept: Vec<&Need> = Vec::new();
        let mut holds = Vec::new();
        for (waits, _, hold) in ahead {
            if self.fits_beside(cap, waits, &kept).is_none() {
                kept.push(waits);
                holds.extend(hold);
            }
        }
        let first = kept.first()?;
        // A host that spaces its starts has one next start, not one a slot.
        let spaced = self.gauges.as_ref().is_some_and(Gauges::spaces_starts);
        (spaced || self.fits_beside(cap, need, &kept).is_some()).then_some(Decision {
            holds,
            why: if first.level == Priority::Urgent && need.level != Priority::Urgent && !need.fix {
                HeldBack::Urgent {
                    ticket: first.ticket,
                }
            } else {
                HeldBack::Queued {
                    ticket: first.ticket,
                }
            },
        })
    }
}
