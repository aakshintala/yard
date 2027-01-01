//! Holding a machine to its month's money (machines.md section 4, "The count"
//! and "At the limit").
//!
//! Edit it for: when yard asks the service what a month has cost, what the
//! money left does to a machine that runs or is to start, and what the person
//! is told of it. The sums are in `machines/cost.rs`.

use super::*;
use crate::dispatcher::waits;
use crate::service::machines::cost::{self, Money, month_of};
use crate::store::Reason;
use crate::store::machines::MachineCost;

/// The `why` of a machine that sleeps because its month's money is used up.
pub(super) const LIMIT_REACHED: &str = "its monthly limit is reached";
/// The least a wake that keeps a disk needs.
const LEAST_KEEP_DISK: i64 = MINUTE;

/// A counted sum, up to the whole cent: a count says no less than it is.
fn counted(amount: f64) -> String {
    dollars((amount * 100.0).ceil() / 100.0)
}

impl Look<'_> {
    /// The month's money. A wake that keeps the disk may use its own share.
    pub(super) fn money(&self) -> Result<Money, PassError> {
        let Pass {
            store, config, now, ..
        } = *self.pass;
        let money = Money::of(store, config, &self.row, &self.watch, now)?;
        Ok(match self.row.why == KEEP_DISK {
            true => money.with_wake(),
            false => money,
        })
    }

    /// Whether the money left is enough to start it for what it is wanted for.
    pub(super) fn affords_start(&self, keep_disk: bool) -> Result<bool, PassError> {
        let money = self.money()?;
        Ok(match keep_disk {
            true => {
                let ends = money.with_wake().after_start().lasts_until();
                ends - self.pass.now >= LEAST_KEEP_DISK
            }
            false => money.wakes(),
        })
    }

    /// Read the price, and keep whether it lets the machine run.
    pub(super) fn read_price(&mut self, machine: Option<&Machine>) -> Result<f64, Unpriced> {
        let price = self.priced(machine);
        self.watch.no_price = price.is_err();
        price
    }

    /// Ask the service what the month has cost: at each start, each stop and
    /// every hour between, and again an hour after an answer that never came.
    pub(super) fn read_cost(&mut self) -> Result<(), PassError> {
        let Pass { store, now, .. } = *self.pass;
        if !self.money()?.counts() {
            return Ok(());
        }
        let runs = store.open_machine_run(self.row.id)?.is_some();
        let due = match self.watch.cost_asked_at {
            None => true,
            Some(asked) if now - asked < HOUR => false,
            asked => runs || self.watch.cost_read_at != asked,
        };
        if !due {
            return Ok(());
        }
        let month = month_of(now);
        let (since, until) = (utc_date(month.start), utc_date(now));
        self.watch.cost_asked_at = Some(now);
        let figure = match self.rental.cost(&self.id, &since, &until) {
            Ok(Some(figure)) if figure.is_finite() && figure >= 0.0 => figure,
            // Yard's own count holds the limit meanwhile.
            _ => return Ok(()),
        };
        let told = store.machine_cost(self.row.id, &month.name)?;
        store.put_machine_cost(
            self.row.id,
            &MachineCost {
                month: month.name.clone(),
                service_cost: Some(figure),
                told: told.is_some_and(|cost| cost.told),
            },
        )?;
        self.watch.cost_read_at = Some(now);
        let own = cost::own_count(store, self.row.id, &self.watch, month.start, now)?;
        if self.watch.differs_told_in.as_ref() == Some(&month.name) {
            return Ok(());
        }
        if self.watch.differs_told_in.take().is_some() {
            // Still open, last month's alert would keep this month's away.
            let text = "A new month's count has begun.";
            self.pass.end_told(&self.row.host, &["cost"], text)?;
        }
        if self.money()?.differs(own, figure) {
            self.watch.differs_told_in = Some(month.name);
            let host = shown_host(&self.row.host);
            self.tell(
                "cost",
                format!(
                    "{host}'s machine: {} counts {} this month, yard counts {}",
                    self.row.service,
                    counted(figure),
                    counted(own)
                ),
                "Yard holds the monthly limit by the higher of the two.",
                "Compare the machine's usage at the service.",
            )?;
        }
        Ok(())
    }

    /// Stop a machine for good once the month's money is about to end: its
    /// jobs first, ten minutes before. Whether it did.
    pub(super) fn stop_at_limit(
        &mut self,
        machine: Option<&Machine>,
        ends: i64,
    ) -> Result<bool, PassError> {
        if self.row.why == KEEP_DISK || self.pass.now < ends.saturating_sub(TEN_MINUTES) {
            return Ok(false);
        }
        self.want(ASLEEP, LIMIT_REACHED.into())?;
        self.tell_limit()?;
        match machine {
            Some(_) => self.go_to_sleep(machine)?,
            None => {
                self.jobs_stopped()?;
            }
        }
        Ok(true)
    }

    /// Tell the person once a month that the limit holds tickets up, and end
    /// that once none waits for money.
    pub(super) fn limit_told(&self) -> Result<(), PassError> {
        let held = |open: &crate::store::OpenWait| {
            open.reason == Reason::HostSpend.name()
                && open.cause.as_deref() == Some(waits::LIMIT)
                && open.host.as_deref() == Some(self.row.host.as_str())
        };
        if self.pass.store.open_waits()?.iter().any(held) {
            return self.tell_limit();
        }
        if self.row.why != LIMIT_REACHED || self.money()?.wakes() {
            let host = &self.row.host;
            let text = format!("{} has money left this month.", shown_host(host));
            self.pass.end_told(host, &["limit"], &text)?;
        }
        Ok(())
    }

    pub(super) fn tell_limit(&self) -> Result<(), PassError> {
        let store = self.pass.store;
        let money = self.money()?;
        let kept = store.machine_cost(self.row.id, &money.month.name)?;
        if kept.as_ref().is_some_and(|cost| cost.told) {
            return Ok(());
        }
        let host = &self.row.host;
        let waiting: Vec<String> = hosts::held_up_by(store, host)?
            .iter()
            .map(TicketId::to_string)
            .collect();
        let waiting = match waiting.is_empty() {
            true => "No ticket waits for it.".to_string(),
            false => format!("These wait: {}.", waiting.join(", ")),
        };
        let first = format!(
            "{}'s machine has used {} of its {} limit this month",
            shown_host(host),
            counted(money.spent()),
            dollars(money.limit)
        );
        let means = format!(
            "{waiting} Yard goes on by itself on {}.",
            utc_date(money.month.end)
        );
        store.joined(|| {
            store.put_machine_cost(
                self.row.id,
                &MachineCost {
                    month: money.month.name.clone(),
                    service_cost: kept.and_then(|cost| cost.service_cost),
                    told: true,
                },
            )?;
            self.tell(
                "limit",
                first,
                &means,
                "To go on at once, raise the host's `monthly_limit_usd`, run `yard host rent` \
                 on it and say yes.",
            )
        })
    }
}
