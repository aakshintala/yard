//! When a machine sleeps because nothing needs it, and when a ticket whose
//! work is on its disk wakes it (machines.md section 3).
//!
//! Edit it for: how long idle lasts and what holds a wake back. What counts
//! as needed is in `dispatcher/rented_need.rs`; how a machine stops is in
//! `pass/stopped.rs`.

use super::*;
use crate::dispatcher::rented_need::{self, Need};

/// In the `why` of a machine its service refused to start.
const REFUSED: &str = "refused to start it: ";

/// The `why` after `service` refused a start.
pub(in crate::service::machines) fn refused_start(service: &str, why: &str) -> String {
    format!("{service} {REFUSED}{why}")
}

/// Whether `why` says a start was refused: yard does not ask again until a
/// person says so with `yard host sleep`.
pub(crate) fn start_was_refused(why: &str) -> bool {
    why.contains(REFUSED)
}

impl Look<'_> {
    /// Put an up machine to sleep once nothing has needed it for its
    /// `idle_minutes`.
    pub(super) fn sleep_when_idle(&mut self, machine: Option<&Machine>) -> Result<(), PassError> {
        let Pass {
            store, config, now, ..
        } = *self.pass;
        let host = self.row.host.clone();
        let settings = config.hosts.get(&host).and_then(|h| h.rented.as_ref());
        let Some(minutes) = settings.map(|rented| rented.idle_minutes) else {
            return Ok(());
        };
        if !self.wanted_up() {
            return Ok(());
        }
        match rented_need::host_need(store, config, self.pass.shared, &host)? {
            Need::Work => {
                self.watch.idle_since = None;
                self.watch.passing_since = None;
            }
            // A pass seen by two looks does work; nothing sleeps under one.
            Need::Passing => match self.watch.passing_since {
                Some(at) if at < now => self.watch.idle_since = None,
                _ => self.watch.passing_since = Some(now),
            },
            Need::Nothing => {
                self.watch.passing_since = None;
                let since = *self.watch.idle_since.get_or_insert(now);
                let idle = i64::try_from(minutes).unwrap_or(i64::MAX);
                if now - since >= idle.saturating_mul(MINUTE) {
                    self.want(ASLEEP, format!("idle: no ticket for {minutes} minutes"))?;
                    self.go_to_sleep(machine)?;
                }
            }
        }
        Ok(())
    }

    /// The ticket a sleeping machine may be woken for now.
    pub(super) fn woken_for(&self) -> Result<Option<TicketId>, PassError> {
        let Pass { store, .. } = *self.pass;
        if self.watch.held
            || self.waiting()
            || !sleeping::may_wake(store, self.pass.shared, &self.row)?
        {
            return Ok(None);
        }
        // Its month's money comes first: the ticket waits for more.
        if !self.affords_start(false)? {
            return Ok(None);
        }
        Ok(rented_need::asks_to_wake(store, &self.row.host)?)
    }

    /// Wake a stopped machine for work on its disk. One still stopping is
    /// woken by the look that finds it stopped.
    pub(super) fn wake_for_work(&mut self, machine: Option<&Machine>) -> Result<(), PassError> {
        if self.wanted_up() {
            return Ok(());
        }
        let Some(ticket) = self.woken_for()? else {
            return Ok(());
        };
        // It stays asleep at a higher price: the owner is asked, and their
        // yes lets the next look go on.
        if let Err(Unpriced::Higher(price)) = self.read_price(machine) {
            return self.ask_price(price);
        }
        self.want(UP, woken_by(ticket))?;
        self.first_start(machine)
    }
}

/// The `why` of a machine up for `ticket`.
pub(super) fn woken_by(ticket: TicketId) -> String {
    format!("{ticket} needs it")
}
