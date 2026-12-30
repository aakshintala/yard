//! Durable check-machine spending reservations and usage, in ticket events.
//! No dispatch: callers reserve before renting and settle only after all setup,
//! check and idle charges are known. Outstanding reservations never expire.

use rusqlite::params;
use serde::{Deserialize, Serialize};

use super::{Store, StoreError};
use crate::values::ids::TicketId;
use crate::values::rental::{self, Limits};

/// `{key, machine, max_seconds, hourly_dollars, dollars}`. The key is a job
/// key, globally unique. Dollars cover the entire possible rental lifetime,
/// including setup, idle and the last deadline after a service crash.
pub const CHECK_MACHINE_RESERVED: &str = "check_machine.reserved";
/// `{key, machine, seconds, dollars, result}`. Seconds and dollars include
/// setup and idle time caused by the run. A missing bill leaves the reservation
/// open; it must not be settled as zero. This event is not a check receipt.
pub const CHECK_MACHINE_USAGE: &str = "check_machine.usage";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckMachineReservation {
    pub key: String,
    pub machine: String,
    pub max_seconds: u64,
    pub hourly_dollars: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckMachineResult {
    Pass,
    Failed,
    NoResult,
    Stopped,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CheckMachineUsage {
    pub key: String,
    pub machine: String,
    pub seconds: u64,
    pub dollars: f64,
    pub result: CheckMachineResult,
}

// Round charges up and the budget down to millionths of a dollar, rather
// than letting many floating-point additions round a charge out of the limit.
fn money(value: f64, up: bool) -> Option<u64> {
    let scaled = value * 1_000_000.0;
    if !scaled.is_finite() || scaled < 0.0 || scaled >= u64::MAX as f64 {
        return None;
    }
    Some(if up { scaled.ceil() } else { scaled.floor() } as u64)
}

fn refused(ticket: TicketId, reason: &str) -> StoreError {
    StoreError::Refused {
        ticket,
        reason: reason.into(),
    }
}

impl Store {
    /// Atomically reserve against this UTC calendar month's usage and every
    /// unsettled reservation (even an earlier month's). False means no new
    /// rental may start: hours are missing, unreadable or below two; the budget
    /// is exhausted; the machine is occupied; or this key has already run.
    /// A fresh limits read from the rental must be supplied for each attempt.
    pub fn reserve_check_machine(
        &self,
        ticket: TicketId,
        run: &CheckMachineReservation,
        monthly_limit_usd: f64,
        limits: &rental::Result<Limits>,
    ) -> Result<bool, StoreError> {
        let dollars = run.hourly_dollars * run.max_seconds as f64 / 3600.0;
        let charge = money(dollars, true).filter(|n| *n > 0);
        let budget = money(monthly_limit_usd, false).filter(|n| *n > 0);
        let (Some(charge), Some(budget)) = (charge, budget) else {
            return Err(refused(
                ticket,
                "check-machine price, lifetime and budget must be positive and finite",
            ));
        };
        if run.key.is_empty() || run.machine.is_empty() {
            return Err(refused(
                ticket,
                "check-machine key and machine are required",
            ));
        }
        if !limits
            .as_ref()
            .ok()
            .and_then(|l| l.hours_remaining)
            .is_some_and(|h| h.is_finite() && h >= 2.0)
        {
            return Ok(false);
        }
        let tx = self.transaction()?;
        let used_key: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM events WHERE name = ?1 AND json_extract(payload, '$.key') = ?2)",
            params![CHECK_MACHINE_RESERVED, run.key], |r| r.get(0))?;
        if used_key {
            return Ok(false);
        }
        // Filter the month and settled reservations in SQL: never read every
        // ticket's history to calculate a month's spend.
        let mut stmt = self.conn.prepare(
            "SELECT name, payload FROM events e WHERE
             (name = ?1 AND strftime('%Y-%m', at / 1000, 'unixepoch') =
                 strftime('%Y-%m', ?3 / 1000, 'unixepoch')) OR
             (name = ?2 AND NOT EXISTS (SELECT 1 FROM events u WHERE u.name = ?1
                 AND json_extract(u.payload, '$.key') = json_extract(e.payload, '$.key')))",
        )?;
        let rows = stmt.query_map(
            params![CHECK_MACHINE_USAGE, CHECK_MACHINE_RESERVED, self.now().0],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )?;
        let mut total = charge;
        for row in rows {
            let (name, text) = row?;
            let payload: serde_json::Value = serde_json::from_str(&text)?;
            if name == CHECK_MACHINE_RESERVED && payload["machine"].as_str() == Some(&run.machine) {
                return Ok(false);
            }
            let amount = payload["dollars"]
                .as_f64()
                .and_then(|v| money(v, true))
                .ok_or_else(|| refused(ticket, "unreadable check-machine charge"))?;
            total = total
                .checked_add(amount)
                .ok_or_else(|| refused(ticket, "check-machine spend overflow"))?;
        }
        if total > budget {
            return Ok(false);
        }
        let mut payload = serde_json::to_value(run)?;
        payload["dollars"] = serde_json::json!(dollars);
        self.append_event(ticket, CHECK_MACHINE_RESERVED, &payload)?;
        tx.commit()?;
        Ok(true)
    }

    /// Record the final bill exactly once, on the reservation's own ticket.
    /// Repeating the same settlement is safe; changing it is refused. An actual
    /// overrun is still recorded truthfully and blocks further spending.
    pub fn settle_check_machine(
        &self,
        ticket: TicketId,
        usage: &CheckMachineUsage,
    ) -> Result<(), StoreError> {
        if money(usage.dollars, true).is_none() {
            return Err(refused(
                ticket,
                "check-machine bill must be finite and nonnegative",
            ));
        }
        let tx = self.transaction()?;
        let mut stmt = self.conn.prepare(
            "SELECT ticket_id, name, payload FROM events WHERE name IN (?1, ?2)
             AND json_extract(payload, '$.key') = ?3 ORDER BY seq",
        )?;
        let rows = stmt.query_map(
            params![CHECK_MACHINE_RESERVED, CHECK_MACHINE_USAGE, usage.key],
            |r| {
                Ok((
                    TicketId(r.get(0)?),
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            },
        )?;
        let mut reserved = false;
        for row in rows {
            let (owner, name, text) = row?;
            if owner != ticket {
                return Err(refused(
                    ticket,
                    "check-machine reservation belongs to another ticket",
                ));
            }
            if name == CHECK_MACHINE_USAGE {
                let previous: CheckMachineUsage = serde_json::from_str(&text)?;
                return if previous == *usage {
                    Ok(())
                } else {
                    Err(refused(ticket, "check-machine bill already recorded"))
                };
            }
            let run: CheckMachineReservation = serde_json::from_str(&text)?;
            if run.machine != usage.machine {
                return Err(refused(ticket, "check-machine bill names another machine"));
            }
            reserved = true;
        }
        if !reserved {
            return Err(refused(ticket, "check-machine reservation missing"));
        }
        self.append_event(ticket, CHECK_MACHINE_USAGE, &serde_json::to_value(usage)?)?;
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
