//! The fence between a ticket's job starts and the owner's Stop.

use super::*;

/// The fence between the starts of a ticket's jobs and the owner's Stop
/// (`docs/design/console-api.md`, stop-lane), one per ticket: a start holds
/// it shared from its read of the ticket's record until the runner's start
/// returns, and a Stop holds it alone across the transaction that parks the
/// ticket. So a start either reads the park and starts nothing, or its job
/// has started before the park commits, and the Stop's scan for the ticket's
/// jobs, which comes after the commit, finds and stops it.
#[derive(Default)]
pub struct Starts {
    tickets: Mutex<HashMap<TicketId, Fence>>,
    changed: Condvar,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
struct Fence {
    /// Starts between their read of the record and the runner's answer.
    starting: usize,
    /// A Stop holds the fence.
    stopping: bool,
    /// Stops waiting for those starts.
    waiting: usize,
    #[cfg(test)]
    starting_waiters: usize,
}

/// A start's hold on its ticket's fence, released when dropped.
pub struct Starting<'a> {
    starts: &'a Starts,
    ticket: TicketId,
}

/// A Stop's hold on its ticket's fence, released when dropped.
pub struct Stopping<'a> {
    starts: &'a Starts,
    ticket: TicketId,
}

impl Starts {
    fn lock(&self) -> MutexGuard<'_, HashMap<TicketId, Fence>> {
        self.tickets.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wait<'a>(
        &self,
        tickets: MutexGuard<'a, HashMap<TicketId, Fence>>,
    ) -> MutexGuard<'a, HashMap<TicketId, Fence>> {
        self.changed
            .wait(tickets)
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Hold `ticket`'s fence for a start, once no Stop holds it.
    pub(super) fn start(&self, ticket: TicketId) -> Starting<'_> {
        let mut tickets = self.lock();
        while tickets.get(&ticket).is_some_and(|fence| fence.stopping) {
            #[cfg(test)]
            {
                tickets.entry(ticket).or_default().starting_waiters += 1;
                self.changed.notify_all();
            }
            tickets = self.wait(tickets);
            #[cfg(test)]
            {
                tickets.entry(ticket).or_default().starting_waiters -= 1;
            }
        }
        tickets.entry(ticket).or_default().starting += 1;
        Starting {
            starts: self,
            ticket,
        }
    }

    /// Hold `ticket`'s fence for a Stop, once no start of it is under way:
    /// one that read the record has had its job started.
    pub(crate) fn stop(&self, ticket: TicketId) -> Stopping<'_> {
        let mut tickets = self.lock();
        tickets.entry(ticket).or_default().waiting += 1;
        self.changed.notify_all();
        while tickets
            .get(&ticket)
            .is_some_and(|fence| fence.starting > 0 || fence.stopping)
        {
            tickets = self.wait(tickets);
        }
        let fence = tickets.entry(ticket).or_default();
        fence.waiting -= 1;
        fence.stopping = true;
        Stopping {
            starts: self,
            ticket,
        }
    }

    /// Whether a start or a Stop of `ticket` is under way now. Never waits, so
    /// it may be asked under a host's slots.
    pub(in crate::service) fn under_way(&self, ticket: TicketId) -> bool {
        self.lock().contains_key(&ticket)
    }

    fn release(&self, ticket: TicketId, change: impl FnOnce(&mut Fence)) {
        let mut tickets = self.lock();
        if let Some(fence) = tickets.get_mut(&ticket) {
            change(fence);
            if *fence == Fence::default() {
                tickets.remove(&ticket);
            }
        }
        self.changed.notify_all();
    }

    /// Block until a Stop of `ticket` waits on a start of it, or `or` holds.
    /// `or` is read again on each [`Starts::wake`]. For tests that press Stop
    /// while a start is under way.
    #[cfg(test)]
    pub(crate) fn until_a_stop_waits(&self, ticket: TicketId, or: impl Fn() -> bool) {
        let mut tickets = self.lock();
        while !or() && tickets.get(&ticket).is_none_or(|fence| fence.waiting == 0) {
            tickets = self.wait(tickets);
        }
    }

    /// Observe a job-end reader blocked by a Stop, or a broken reader
    /// returning instead. No scheduler timing is used by the gate test.
    #[cfg(test)]
    pub(crate) fn until_a_start_waits(&self, ticket: TicketId, or: impl Fn() -> bool) {
        let mut tickets = self.lock();
        while !or()
            && tickets
                .get(&ticket)
                .is_none_or(|fence| fence.starting_waiters == 0)
        {
            tickets = self.wait(tickets);
        }
    }

    /// Whether a Stop holds `ticket`'s fence. For tests that look from inside
    /// the Stop's scan.
    #[cfg(test)]
    pub(crate) fn is_stopping(&self, ticket: TicketId) -> bool {
        self.lock().get(&ticket).is_some_and(|fence| fence.stopping)
    }

    /// Wake [`Starts::until_a_stop_waits`] to read its `or` again.
    #[cfg(test)]
    pub(crate) fn wake(&self) {
        let _tickets = self.lock();
        self.changed.notify_all();
    }
}

impl Drop for Starting<'_> {
    fn drop(&mut self) {
        self.starts
            .release(self.ticket, |fence| fence.starting -= 1);
    }
}

impl Drop for Stopping<'_> {
    fn drop(&mut self) {
        self.starts
            .release(self.ticket, |fence| fence.stopping = false);
    }
}
