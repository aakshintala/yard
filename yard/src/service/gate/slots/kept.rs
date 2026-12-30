//! The one build slot of a host kept for a ticket that waited for a slot
//! and goes on now (t-2493), and the waiting tickets a freed slot is held
//! for until their next pass. In memory only: a restart keeps nothing.

use super::*;

/// How long after its job starts a slot stays kept for a ticket.
const KEPT_FOR: Duration = Duration::from_secs(300);

/// The slot kept for `ticket`, whose job starts or has started and has not
/// claimed it.
pub(super) struct Kept {
    pub(super) ticket: TicketId,
    need: Need,
    /// The ticket's job and when its time runs out, once it started.
    pub(super) job: Option<(String, Duration)>,
}

/// A ticket that waits for a slot and holds no job: its last pass asked for
/// one to be kept and got none.
pub(super) struct Seeker {
    need: Need,
    /// Until when it counts with no further ask: its next pass is due before.
    pub(super) until: Duration,
    /// It asked in the pass now running.
    asked: bool,
}

/// Whether a build may displace a lower-ranked kept slot.
fn passes_kept(need: &Need, kept: &Need) -> bool {
    !kept.fix
        && (need.fix
            || (need.level == crate::types::Priority::Urgent
                && kept.level != crate::types::Priority::Urgent)
            || (need.first
                && need.level != crate::types::Priority::Urgent
                && kept.level != crate::types::Priority::Urgent
                && !kept.first))
}

impl Taken {
    /// The slot kept now, if its time has not run out and no unclaimed run
    /// of its ticket has it.
    fn kept_now(&self) -> Option<&Kept> {
        let now = self.monotonic();
        let kept = self.kept.as_ref()?;
        let over = kept.job.as_ref().is_some_and(|(_, until)| *until <= now);
        let taken = self.unclaimed.keys().any(|key| {
            let need = self.keys.get(key);
            need.is_some_and(|need| need.ticket == Some(kept.ticket))
        });
        (!over && !taken).then_some(kept)
    }

    /// The kept slot, as a build asking `need` sees it: its ticket and
    /// promise, absent for its own build or a higher-ranked build that may
    /// take it.
    pub(super) fn kept_from(&self, need: &Need) -> Option<(TicketId, &Need)> {
        let kept = self.kept_now()?;
        let own = need.ticket == Some(kept.ticket);
        let passes = need.fix || passes_kept(need, &kept.need);
        (!own && !passes).then_some((kept.ticket, &kept.need))
    }

    /// The waiting ticket a free slot is held for ahead of a build asking
    /// `need` that waits since `began`: the first in the order, and none
    /// while a slot is kept, so one slot at most is idle for these tickets.
    pub(super) fn seeking(
        &self,
        cap: u32,
        need: &Need,
        began: Duration,
        now: Duration,
    ) -> Option<(&Need, Duration)> {
        if self.kept_now().is_some() {
            return None;
        }
        self.seekers
            .iter()
            .filter(|(ticket, seeker)| {
                need.ticket != Some(**ticket)
                    && now < seeker.until
                    && self.protects(Some(**ticket), now)
            })
            // Another job may have taken the last job slot since it asked.
            .filter(|(ticket, seeker)| self.job_room_for(**ticket, &seeker.need))
            .filter_map(|(ticket, seeker)| Some((&seeker.need, self.tickets.get(ticket)?.began)))
            .filter(|(waits, since)| {
                order::goes_before(waits, need)
                    || (!order::goes_before(need, waits) && *since < began)
            })
            .filter(|(waits, _)| self.held(cap, waits).is_none())
            .min_by(|(a, a_since), (b, b_since)| {
                use std::cmp::Ordering;
                if order::goes_before(a, b) {
                    Ordering::Less
                } else if order::goes_before(b, a) {
                    Ordering::Greater
                } else {
                    a_since.cmp(b_since).then_with(|| a.ticket.cmp(&b.ticket))
                }
            })
    }

    pub(super) fn seeker_until(&self, ticket: TicketId, cap: u32) -> Option<Duration> {
        let seeker = self.seekers.get(&ticket)?;
        (self.kept_now().is_none()
            && self.job_room_for(ticket, &seeker.need)
            && self.held(cap, &seeker.need).is_none())
        .then_some(seeker.until)
    }

    /// Whether `ticket`'s job, asking `need`, has a job slot to start in.
    fn job_room_for(&self, ticket: TicketId, need: &Need) -> bool {
        !need.takes_job
            || self.job_room(&JobAsk {
                ticket: Some(ticket),
                repo: need.repo.clone(),
                fix: need.fix,
            })
    }

    /// `ticket` has its slot, or can no longer use one: none is kept or held
    /// for it. Whether one was.
    pub(super) fn unkeep(&mut self, ticket: TicketId) -> bool {
        let kept = self.kept.take_if(|kept| kept.ticket == ticket).is_some();
        self.seekers.remove(&ticket).is_some() || kept
    }

    /// The job under `key` ended: a slot kept for it is free. Whether one was.
    pub(super) fn unkeep_job(&mut self, key: &str) -> bool {
        let of_job = |kept: &mut Kept| kept.job.as_ref().is_some_and(|(job, _)| job == key);
        self.kept.take_if(of_job).is_some()
    }

    /// Whether a slot is kept for the job under `key`.
    pub(super) fn keeps_for_job(&self, key: &str) -> bool {
        let job = self.kept.as_ref().and_then(|kept| kept.job.as_ref());
        job.is_some_and(|(job, _)| job == key)
    }

    /// A higher-ranked build took a slot: when it was the kept one, none is
    /// kept any longer.
    pub(super) fn displace_kept(&mut self, cap: u32) {
        let gone = self.kept_now().is_some_and(|kept| {
            matches!(
                self.fits(cap, &kept.need),
                Some(HeldBack::Full | HeldBack::RepoFull { .. })
            )
        });
        if gone {
            self.kept = None;
        }
    }

    /// The pass over `ticket` ended. Whether a slot was let go.
    pub(super) fn end_seek(&mut self, ticket: TicketId) -> bool {
        match self.seekers.get_mut(&ticket) {
            Some(seeker) if seeker.asked => {
                seeker.asked = false;
                self.kept.take_if(|kept| kept.ticket == ticket).is_some()
            }
            _ => self.unkeep(ticket),
        }
    }
}

impl BuildSlots {
    /// Keep a slot for `ticket`, which waits for one, when one is free and
    /// goes to it by the slot order; whether one is kept. It is kept until a
    /// run of the ticket claims it, its check takes it, its job ends, its
    /// pass ends with no job, or [`KEPT_FOR`] after its job started
    /// ([`BuildSlots::keep_until`]). Refused, a slot that comes
    /// free before the ticket's next pass is held for it in its turn.
    pub fn keep_for(&self, ticket: TicketId, need: &Need) -> bool {
        // Read before the slots' lock is taken.
        let stops = match self.ledger.get() {
            Some((_, ledger)) => ledger.stops(ticket),
            None => None,
        };
        let left_merge = match self.ledger.get() {
            Some((_, ledger)) if need.first => ledger.left_merge(ticket),
            _ => None,
        };
        let mut taken = self.lock();
        for (reaped, number) in taken.reap() {
            self.log("free", &reaped, number, Some("claim overdue"));
            self.forget(&reaped);
        }
        self.reap_ended(&mut taken);
        let now = taken.monotonic();
        if taken.kept_now().is_none() {
            taken.kept = None;
        }
        let waiting = |kept: &Kept| kept.ticket == ticket && kept.job.is_none();
        if taken.kept.as_ref().is_some_and(waiting) {
            return true;
        }
        taken.unkeep(ticket);
        let began = taken.place_of(ticket, need.first, stops, left_merge, now);
        // A higher-ranked fix, urgent build or merge check may take the
        // kept slot before any command claims it.
        let may = taken
            .kept
            .as_ref()
            .is_none_or(|kept| passes_kept(need, &kept.need));
        self.end_holds(&mut taken);
        let mut wanted = Vec::new();
        let kept = may
            && loop {
                let Some(decision) = taken.held_behind(self.cap(), None, need, began, now) else {
                    break true;
                };
                wanted.extend(self.observe_holds(&mut taken, &decision.holds));
                if decision.holds.iter().all(|hold| {
                    hold.rule == Rule::KeptJob || taken.protects(Some(hold.ticket), now)
                }) {
                    break false;
                }
            };
        if kept {
            taken.kept = Some(Kept {
                ticket,
                need: need.clone(),
                job: None,
            });
        } else {
            let until = now + Duration::from_secs(need.retry_secs) + order::AWAY_PAST;
            taken.seekers.insert(
                ticket,
                Seeker {
                    need: need.clone(),
                    until,
                    asked: true,
                },
            );
        }
        self.end_holds(&mut taken);
        self.changed.notify_all();
        drop(taken);
        self.wake_tickets(wanted);
        kept
    }

    /// `ticket`'s job started under `key`: a slot kept for it stays kept
    /// [`KEPT_FOR`] from now, or until the job ends.
    pub fn keep_until(&self, ticket: TicketId, key: &str) {
        let mut taken = self.lock();
        let until = taken.monotonic() + KEPT_FOR;
        if let Some(kept) = taken.kept.as_mut().filter(|kept| kept.ticket == ticket) {
            kept.job = Some((key.to_string(), until));
        }
    }

    /// Nothing is about to start `ticket`'s job: a slot kept for it whose
    /// job never started is free.
    pub fn drop_unstarted(&self, ticket: TicketId) {
        let mut taken = self.lock();
        let unstarted = |kept: &mut Kept| kept.ticket == ticket && kept.job.is_none();
        if taken.kept.take_if(unstarted).is_some() {
            self.changed.notify_all();
        }
    }

    /// The waiting tickets a freed slot may be held for.
    pub fn seekers(&self) -> Vec<TicketId> {
        self.lock().seekers.keys().copied().collect()
    }

    /// Hold no freed slot for the waiting tickets `can` says cannot start
    /// now. Their places stay.
    pub fn retain_seekers(&self, can: impl Fn(TicketId) -> bool) {
        let mut taken = self.lock();
        let before = taken.seekers.len();
        taken.seekers.retain(|ticket, _| can(*ticket));
        self.end_holds(&mut taken);
        if taken.seekers.len() != before {
            self.changed.notify_all();
        }
    }

    /// The ticket a slot is kept for and, once its job started, the seconds
    /// left.
    pub fn kept(&self) -> Option<(TicketId, Option<u64>)> {
        let taken = self.lock();
        let kept = taken.kept_now()?;
        let left = kept
            .job
            .as_ref()
            .map(|(_, until)| until.saturating_sub(taken.monotonic()).as_secs());
        Some((kept.ticket, left))
    }

    /// Whether `ticket`'s job, asking `need`, has a job slot here now, kept
    /// for a waiter or not.
    pub fn job_room_now(&self, ticket: TicketId, need: &Need) -> bool {
        self.lock().job_room_for(ticket, need)
    }
}
