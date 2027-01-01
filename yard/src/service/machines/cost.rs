//! What a rented machine costs and how long its money lasts (machines.md
//! section 4, "The count" and "At the limit").
//!
//! Edit it for: what counts towards a month, what is set aside, and which
//! ticket the money left is enough for. All of it is read from the store, so
//! the dispatcher and the pass decide by the same figures. Asking the service
//! for its figure, moving the deadline and telling the person are in
//! `pass/spend.rs`.

use crate::config::Config;
use crate::ports::rental::Facts;
use crate::store::days_from_civil;
use crate::store::machines::{MachineWatch, RentedMachine, utc_date};
use crate::store::{Store, StoreError};

const HOUR_MS: f64 = 3_600_000.0;
/// How long a wake that only keeps a disk runs: its money is set aside.
pub(super) const KEEP_DISK_WAKE_SECS: u64 = 10 * 60;
/// The least running money that wakes a machine for a ticket whose work is on
/// it. Yard stops jobs ten minutes before the money ends, so what such a stop
/// leaves never starts the machine again.
const LEAST_WAKE_MS: i64 = 20 * 60 * 1000;

/// A calendar month in UTC, in milliseconds: `[start, end)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Month {
    /// `YYYY-MM`, the name its cost is kept under.
    pub name: String,
    pub start: i64,
    pub end: i64,
}

pub(crate) fn month_of(at: i64) -> Month {
    let date = utc_date(at);
    let number = |part: &str| part.parse::<i64>().unwrap_or(1);
    let (year, month) = (number(&date[..4]), number(&date[5..7]));
    let next = match month {
        12 => (year + 1, 1),
        _ => (year, month + 1),
    };
    let day = 24 * 60 * 60 * 1000;
    Month {
        name: date[..7].into(),
        start: days_from_civil(year, month, 1) * day,
        end: days_from_civil(next.0, next.1, 1) * day,
    }
}

/// The month's money of one machine, in dollars.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Money {
    pub month: Month,
    now: i64,
    pub limit: f64,
    /// What the month has cost, by the higher of the two counts, each with
    /// its storage.
    spent: f64,
    /// What storage still to be charged takes beyond `spent`.
    rest: f64,
    /// Storage for a whole month.
    storage: f64,
    /// One wake that keeps the disk.
    wake: f64,
    start_charge: f64,
    price: f64,
    /// The person agreed to terms for it. A machine yard only found has none,
    /// and nothing of it is counted.
    agreed: bool,
}

impl Money {
    /// The money of `machine` at `now`, with at most `limit` a month. `watch`
    /// holds what the service said last.
    pub(crate) fn read(
        store: &Store,
        machine: &RentedMachine,
        watch: &MachineWatch,
        limit: f64,
        now: i64,
    ) -> Result<Money, StoreError> {
        let month = month_of(now);
        let storage = machine.storage_price;
        // Yard's count holds the whole month's storage from its first day.
        let own = own_count(store, machine.id, watch, month.start, now)? + storage;
        let told = store
            .machine_cost(machine.id, &month.name)?
            .and_then(|cost| cost.service_cost);
        let (told, to_come) = match told {
            // The figure holds the storage charged until it was read, and
            // nothing of what ran since.
            Some(told) => {
                let read = watch.cost_read_at.unwrap_or(now);
                let read = read.clamp(month.start, now);
                let since = own_count(store, machine.id, watch, read, now)?;
                let left = (month.end - read) as f64 / (month.end - month.start) as f64;
                (told + since, storage * left)
            }
            None => (0.0, 0.0),
        };
        let spent = own.max(told);
        let price = machine.hourly_price;
        Ok(Money {
            month,
            now,
            limit,
            spent,
            rest: own.max(told + to_come) - spent,
            storage,
            wake: match watch.keeps_disk {
                true => KEEP_DISK_WAKE_SECS as f64 / 3600.0 * price + watch.start_charge,
                false => 0.0,
            },
            start_charge: watch.start_charge,
            price,
            agreed: price > 0.0 || machine.monthly_limit > 0.0,
        })
    }

    /// The money of a machine in the config, held to the lower of the limit
    /// agreed and the one the config names now.
    pub(crate) fn of(
        store: &Store,
        config: &Config,
        machine: &RentedMachine,
        watch: &MachineWatch,
        now: i64,
    ) -> Result<Money, StoreError> {
        Money::read(store, machine, watch, limit(config, machine), now)
    }

    /// Whether the person agreed to terms, so that its cost is counted.
    pub(super) fn counts(&self) -> bool {
        self.agreed
    }

    /// What the month has cost, with its storage.
    pub(crate) fn spent(&self) -> f64 {
        self.spent
    }

    /// The same money for a wake that keeps the disk: it uses what was set
    /// aside for it.
    pub(super) fn with_wake(mut self) -> Money {
        self.wake = 0.0;
        self
    }

    /// The same money once a machine at rest has been started.
    pub(crate) fn after_start(mut self) -> Money {
        self.spent += self.start_charge;
        self
    }

    fn left(&self) -> f64 {
        self.limit - self.spent - self.rest - self.wake
    }

    /// How long the machine can run on what is left of the month's money.
    fn runs_for(&self, left: f64) -> i64 {
        match (self.agreed, self.price > 0.0) {
            (false, _) => i64::MAX,
            (true, true) => (left / self.price * HOUR_MS).max(0.0).round() as i64,
            (true, false) if left >= 0.0 => i64::MAX,
            (true, false) => 0,
        }
    }

    /// Until when it can run without a stop. A new month brings its own money.
    pub(super) fn lasts_until(&self) -> i64 {
        let ends = self.now.saturating_add(self.runs_for(self.left()));
        if ends < self.month.end {
            return ends;
        }
        let fresh = self.runs_for(self.limit - self.storage - self.wake);
        self.month.end.saturating_add(fresh)
    }

    /// Whether a new ticket that needs `hours` of a host still fits.
    pub(crate) fn takes_new(&self, hours: f64) -> bool {
        let left = self.runs_for(self.left());
        left == i64::MAX || left as f64 / HOUR_MS >= hours
    }

    /// Whether a sleeping machine may wake for a ticket that is placed there.
    pub(crate) fn wakes(&self) -> bool {
        self.clone().after_start().lasts_until() - self.now >= LEAST_WAKE_MS
    }

    /// The service's `figure` and yard's count, when they are further apart
    /// than a tenth and a dollar. `own` is without storage, and the figure may
    /// hold any part of the month's.
    pub(super) fn differs(&self, own: f64, figure: f64) -> bool {
        let gap = (own - figure).max(figure - own - self.storage);
        self.agreed && gap > 1.0 && gap > own.max(figure) / 10.0
    }
}

/// Keep what `facts` say of a service's charges, for [`Money`].
pub(super) fn note_facts(watch: &mut MachineWatch, facts: &Facts) {
    watch.start_charge = facts.start_charge;
    watch.keeps_disk = facts.disk_retention_days.is_some();
}

/// The lower of the limit agreed and the one in the config now.
pub(crate) fn limit(config: &Config, machine: &RentedMachine) -> f64 {
    let named = config
        .hosts
        .get(&machine.host)
        .and_then(|host| host.rented.as_ref())
        .map(|rented| rented.monthly_limit_usd.0);
    named.map_or(machine.monthly_limit, |now| now.min(machine.monthly_limit))
}

/// Yard's own count of running time and starts in `[from, until)`, by the
/// calls it sent: a lost answer counts, a refused call does not. Each start
/// counts at the charge of its own time.
pub(super) fn own_count(
    store: &Store,
    machine: i64,
    watch: &MachineWatch,
    from: i64,
    until: i64,
) -> Result<f64, StoreError> {
    let hours: f64 = store
        .machine_runs_between(machine, from, until)?
        .iter()
        .map(|run| {
            let ended = run.ended_at.unwrap_or(until);
            (ended - run.started_at) as f64 / HOUR_MS * run.hourly_price
        })
        .sum();
    let starts = store.machine_start_charges(machine, from, until, watch.start_charge)?;
    Ok(hours + starts)
}

#[cfg(test)]
#[path = "cost_tests.rs"]
mod tests;
