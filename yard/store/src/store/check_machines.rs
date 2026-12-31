//! Durable check-machine spending reservations and usage, in ticket events.
//! Callers (`service::check_machines`) reserve before renting and settle only
//! after all setup, check and idle charges are known. Outstanding reservations
//! never expire. What a run is doing is read back from these events alone.

use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

use super::{Store, StoreError};
use crate::values::git::Worktree;
use crate::values::ids::{CommitSha, TicketId, Timestamp};
use crate::values::rental::{self, Limits};

/// `{key, machine, head, base, max_seconds, hourly_dollars, dollars}`. The key
/// is a job key, globally unique; `machine` is the machine's label; `head` and
/// `base` are the commits checked and used as `origin/main`. Dollars cover the
/// entire possible rental lifetime, including setup, idle and the last deadline
/// after a service crash.
pub const CHECK_MACHINE_RESERVED: &str = "check_machine.reserved";
/// `{key, machine_id, process}`. Written with a null process just before the
/// detached command is started and again with its process id after, so a crash
/// between the two is an unknown start and is never repeated.
pub const CHECK_MACHINE_STARTED: &str = "check_machine.started";
/// `{key, machine, seconds, paid_until_ms, dollars, result, correction}`.
/// Seconds and dollars include setup and idle time caused by the run. A missing
/// bill leaves the reservation open; it must not be settled as zero. A later
/// event for the key with `correction` true replaces the bill: its machine was
/// stopped before the time the bill paid for. This event is not a check receipt.
pub const CHECK_MACHINE_USAGE: &str = "check_machine.usage";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckMachineReservation {
    pub key: String,
    pub machine: String,
    pub head: CommitSha,
    pub base: CommitSha,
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
    /// The time up to which the bill pays for the machine, idle time ahead
    /// included, in milliseconds since the Unix epoch.
    #[serde(default)]
    pub paid_until_ms: i64,
    pub dollars: f64,
    pub result: CheckMachineResult,
    /// Whether this replaces the run's earlier bill.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub correction: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckMachineStart {
    pub key: String,
    /// The rental's own id for the machine.
    pub machine_id: String,
    pub process: Option<u64>,
}

/// Everything recorded of one job key's run on a check machine.
#[derive(Debug, Clone)]
pub struct CheckMachineRun {
    pub ticket: TicketId,
    pub reserved_at: Timestamp,
    pub reservation: CheckMachineReservation,
    /// The newest start recorded.
    pub start: Option<CheckMachineStart>,
    pub usage: Option<CheckMachineUsage>,
}

/// The run of no-results that ends at the newest settled check, stopped runs
/// left out, counted to [`NO_RESULT_LIMIT`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoResultStreak {
    pub count: usize,
    pub newest: Timestamp,
}
/// No-results in a row after which nothing is sent for a while.
pub const NO_RESULT_LIMIT: usize = 3;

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
            "SELECT EXISTS(SELECT 1 FROM events WHERE name IN ('check_machine.reserved', 'check_machine.started', 'check_machine.usage')
             AND name = ?1 AND json_extract(payload, '$.key') = ?2)",
            params![CHECK_MACHINE_RESERVED, run.key], |r| r.get(0))?;
        if used_key {
            return Ok(false);
        }
        // Filter the month and settled reservations in SQL: never read every
        // ticket's history to calculate a month's spend.
        let mut stmt = self.conn.prepare(
            "SELECT name, payload FROM events e WHERE
             name IN ('check_machine.reserved', 'check_machine.started', 'check_machine.usage') AND
             ((name = ?1 AND strftime('%Y-%m', at / 1000, 'unixepoch') =
                 strftime('%Y-%m', ?3 / 1000, 'unixepoch') AND NOT EXISTS (
                 SELECT 1 FROM events n WHERE n.name IN
                 ('check_machine.reserved', 'check_machine.started', 'check_machine.usage')
                 AND n.name = ?1 AND n.seq > e.seq
                 AND json_extract(n.payload, '$.key') = json_extract(e.payload, '$.key'))) OR
             (name = ?2 AND NOT EXISTS (SELECT 1 FROM events u WHERE u.name IN
                 ('check_machine.reserved', 'check_machine.started', 'check_machine.usage')
                 AND u.name = ?1
                 AND json_extract(u.payload, '$.key') = json_extract(e.payload, '$.key'))))",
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
    /// overrun is still recorded truthfully and blocks further spending. Time
    /// an earlier bill on the machine paid for past this one's is taken back.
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
            "SELECT ticket_id, name, payload FROM events WHERE
             name IN ('check_machine.reserved', 'check_machine.started', 'check_machine.usage')
             AND name IN (?1, ?2) AND json_extract(payload, '$.key') = ?3 ORDER BY seq",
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
        self.take_back_unused(usage)?;
        tx.commit()?;
        Ok(())
    }

    /// Correct every other bill on `newest`'s machine that pays past the time
    /// `newest` does: the machine will not be there for it.
    fn take_back_unused(&self, newest: &CheckMachineUsage) -> Result<(), StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT ticket_id, payload FROM events e WHERE
             name IN ('check_machine.reserved', 'check_machine.started', 'check_machine.usage')
             AND name = ?1 AND json_extract(payload, '$.machine') = ?2
             AND json_extract(payload, '$.paid_until_ms') > ?3
             AND NOT EXISTS (SELECT 1 FROM events n WHERE n.name IN
                 ('check_machine.reserved', 'check_machine.started', 'check_machine.usage')
                 AND n.name = ?1 AND n.seq > e.seq
                 AND json_extract(n.payload, '$.key') = json_extract(e.payload, '$.key'))",
        )?;
        let paid = stmt
            .query_map(
                params![CHECK_MACHINE_USAGE, newest.machine, newest.paid_until_ms],
                |r| Ok((TicketId(r.get(0)?), r.get::<_, String>(1)?)),
            )?
            .collect::<Result<Vec<_>, _>>()?;
        for (ticket, text) in paid {
            let mut bill: CheckMachineUsage = serde_json::from_str(&text)?;
            let unused = u64::try_from((bill.paid_until_ms - newest.paid_until_ms) / 1000)
                .unwrap_or(0)
                .min(bill.seconds);
            if unused == 0 {
                continue;
            }
            bill.dollars *= (bill.seconds - unused) as f64 / bill.seconds as f64;
            bill.seconds -= unused;
            bill.paid_until_ms = newest.paid_until_ms;
            bill.correction = true;
            self.append_event(ticket, CHECK_MACHINE_USAGE, &serde_json::to_value(&bill)?)?;
        }
        Ok(())
    }

    /// Record that `start`'s command is about to be started, or has been.
    /// Refused once the run is settled.
    pub fn start_check_machine(&self, start: &CheckMachineStart) -> Result<(), StoreError> {
        let tx = self.transaction()?;
        let run = self.check_machine_run(&start.key)?;
        let Some(run) = run.filter(|run| run.usage.is_none()) else {
            return Err(refused(
                key_ticket(&start.key).unwrap_or(TicketId(0)),
                "check-machine run is not open",
            ));
        };
        self.append_event(
            run.ticket,
            CHECK_MACHINE_STARTED,
            &serde_json::to_value(start)?,
        )?;
        tx.commit()?;
        Ok(())
    }

    /// The run a job key has on a check machine, open or settled. `None` for
    /// a job that never left the lanes' own hosts.
    pub fn check_machine_run(&self, key: &str) -> Result<Option<CheckMachineRun>, StoreError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT ticket_id, at, name, payload FROM events WHERE
             name IN ('check_machine.reserved', 'check_machine.started', 'check_machine.usage')
             AND json_extract(payload, '$.key') = ?1
             AND (?2 IS NULL OR ticket_id = ?2) ORDER BY seq",
        )?;
        let rows = stmt.query_map(params![key, key_ticket(key).map(|t| t.0)], |r| {
            Ok((
                TicketId(r.get(0)?),
                Timestamp(r.get(1)?),
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?;
        let mut run: Option<CheckMachineRun> = None;
        for row in rows {
            let (ticket, reserved_at, name, text) = row?;
            match (name.as_str(), &mut run) {
                (CHECK_MACHINE_RESERVED, _) => {
                    run = Some(CheckMachineRun {
                        ticket,
                        reserved_at,
                        reservation: serde_json::from_str(&text)?,
                        start: None,
                        usage: None,
                    });
                }
                (CHECK_MACHINE_STARTED, Some(run)) => run.start = serde_json::from_str(&text)?,
                (CHECK_MACHINE_USAGE, Some(run)) => run.usage = serde_json::from_str(&text)?,
                _ => {}
            }
        }
        Ok(run)
    }

    /// Whether `head` was ever sent to a check machine for `ticket`: one head
    /// is sent once.
    pub fn check_machine_head_sent(
        &self,
        ticket: TicketId,
        head: &CommitSha,
    ) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM events WHERE ticket_id = ?1 AND name = ?2
             AND json_extract(payload, '$.head') = ?3)",
            params![ticket.0, CHECK_MACHINE_RESERVED, head.0],
            |r| r.get(0),
        )?)
    }

    /// The worktree and branch the ticket's newest claim or move recorded,
    /// without folding its history.
    pub fn recorded_worktree(&self, ticket: TicketId) -> Result<Option<Worktree>, StoreError> {
        let found: Option<String> = self
            .conn
            .query_row(
                "SELECT json_extract(payload, '$.worktree') FROM events WHERE ticket_id = ?1
                 AND json_extract(payload, '$.worktree.branch') IS NOT NULL
                 ORDER BY seq DESC LIMIT 1",
                [ticket.0],
                |r| r.get(0),
            )
            .optional()?;
        Ok(found.map(|text| serde_json::from_str(&text)).transpose()?)
    }

    /// The no-results at the end of the settled runs of every ticket.
    pub fn check_machine_no_results(&self) -> Result<Option<NoResultStreak>, StoreError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT at, json_extract(payload, '$.result') FROM events WHERE
             name IN ('check_machine.reserved', 'check_machine.started', 'check_machine.usage')
             AND name = ?1 AND json_extract(payload, '$.result') <> 'stopped'
             AND json_extract(payload, '$.correction') IS NULL
             ORDER BY seq DESC LIMIT ?2",
        )?;
        let rows = stmt
            .query_map(
                params![CHECK_MACHINE_USAGE, NO_RESULT_LIMIT as i64 + 1],
                |r| Ok((Timestamp(r.get(0)?), r.get::<_, String>(1)?)),
            )?
            .collect::<Result<Vec<_>, _>>()?;
        let count = rows.iter().take_while(|(_, r)| r == "no_result").count();
        Ok(rows
            .first()
            .filter(|_| count > 0)
            .map(|(newest, _)| NoResultStreak {
                count,
                newest: *newest,
            }))
    }

    /// Until when the newest bill on the machine labelled `label` has paid
    /// for it.
    pub fn check_machine_idle_until(&self, label: &str) -> Result<Option<Timestamp>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT COALESCE(json_extract(payload, '$.paid_until_ms'), 0)
             FROM events WHERE
             name IN ('check_machine.reserved', 'check_machine.started', 'check_machine.usage')
             AND name = ?1 AND json_extract(payload, '$.machine') = ?2
             ORDER BY seq DESC LIMIT 1",
                params![CHECK_MACHINE_USAGE, label],
                |r| r.get(0).map(Timestamp),
            )
            .optional()?)
    }

    /// Whether any run is reserved on the machine labelled `label` and not
    /// settled.
    pub fn check_machine_busy(&self, label: &str) -> Result<bool, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT 1 FROM events e WHERE
             name IN ('check_machine.reserved', 'check_machine.started', 'check_machine.usage')
             AND name = ?1 AND json_extract(payload, '$.machine') = ?3
             AND NOT EXISTS (SELECT 1 FROM events u WHERE u.name IN
                 ('check_machine.reserved', 'check_machine.started', 'check_machine.usage')
                 AND u.name = ?2
                 AND json_extract(u.payload, '$.key') = json_extract(e.payload, '$.key'))
             LIMIT 1",
                params![CHECK_MACHINE_RESERVED, CHECK_MACHINE_USAGE, label],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }
}

/// The ticket a job key names, so its run is looked up by ticket.
fn key_ticket(key: &str) -> Option<TicketId> {
    crate::values::job_key::key_ticket(key)?.parse().ok()
}

#[cfg(test)]
mod tests;
