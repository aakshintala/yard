//! Persistent rented lane-host facts, operations and priced running spans.
//! The service and the caller decide state; this module only records facts.
//!
//! Edit it for: the durable record of rented hosts (machines.md sections 1 and 4).

use rusqlite::{OptionalExtension, params};

use super::{Store, StoreError};

/// One machine and the terms of the person's yes. Times are UTC milliseconds.
#[derive(Debug, Clone, PartialEq)]
pub struct RentedMachine {
    pub id: i64,
    pub host: String,
    pub service: String,
    pub service_id: Option<String>,
    pub label: String,
    pub wanted: String,
    pub why: String,
    pub setup_step: Option<String>,
    pub leaving_step: Option<String>,
    pub question: String,
    pub size: String,
    pub hourly_price: f64,
    pub storage_price: f64,
    pub plan: String,
    pub monthly_limit: f64,
    pub gone: bool,
}

/// A durable intent and, when received, its answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MachineOp {
    pub id: i64,
    pub machine: i64,
    pub operation: String,
    pub key: String,
    pub sent_at: i64,
    pub answer: Option<String>,
    pub answered_at: Option<i64>,
}

/// One interval at one running price. An absent end means it is still open.
#[derive(Debug, Clone, PartialEq)]
pub struct MachineRun {
    pub id: i64,
    pub machine: i64,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub hourly_price: f64,
}

/// The service's monthly figure and whether the person was told.
#[derive(Debug, Clone, PartialEq)]
pub struct MachineCost {
    pub month: String,
    pub service_cost: Option<f64>,
    pub told: bool,
}

/// What the rented-machine pass remembers of one machine between two looks at
/// it (machines.md section 3). Kept, so a restart goes on from it. Times are
/// UTC milliseconds.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct MachineWatch {
    /// The `wanted` the pass last acted on. A change starts a new stretch:
    /// the fields down to `down_since` are cleared.
    pub judged: Option<String>,
    /// The machine has started in this stretch, so `stopped` is a stop.
    pub started: bool,
    /// The first read of `up` in this stretch.
    pub up_since: Option<i64>,
    /// Since when yard waits for its jobs to stop before it stops it.
    pub draining_since: Option<i64>,
    /// Since when yard has asked the runner to make the machine ready for a
    /// stop, and whether it has answered that it is.
    pub preparing_since: Option<i64>,
    pub prepared: bool,
    pub stop_sent_at: Option<i64>,
    pub stop_tries: u32,
    /// The machine has been read as stopped since it was wanted asleep.
    pub settled: bool,
    /// How far the one stop and one start of a failed machine have gone.
    pub recovery: u32,
    /// Since when nothing has needed the machine.
    pub idle_since: Option<i64>,
    /// The look that found only a dispatcher pass on it.
    pub passing_since: Option<i64>,
    pub no_answer_since: Option<i64>,
    /// Since when the host is down, for `yard status`.
    pub down_since: Option<i64>,
    /// The service said to wait until then before another changing call.
    pub retry_at: Option<i64>,
    /// Since when a leaving step has waited on another service.
    pub leave_waits_since: Option<i64>,
    /// When the machine stopped: the service keeps its disk from then.
    pub stopped_at: Option<i64>,
    /// When it last stopped without yard asking.
    pub unasked_at: Option<i64>,
    /// It stopped unasked twice within an hour: yard starts it no more.
    pub held: bool,
    /// The deadline yard last set, and when.
    pub deadline: Option<i64>,
    pub deadline_moved_at: Option<i64>,
    /// The higher hourly price a new yes was last asked for.
    pub asked_price: Option<f64>,
    /// When the person was asked about a machine no config names.
    pub asked_left: Option<i64>,
    /// Its worker last said that it takes only tickets marked for its host.
    pub only_marked: bool,
    /// When the person was asked about a machine no ticket has used.
    pub asked_unused: Option<i64>,
    /// What each start costs, and whether the service drops a stopped disk:
    /// kept, so that the money left is counted without asking the service.
    pub start_charge: f64,
    pub keeps_disk: bool,
    /// When yard last asked the service for its figure of the month's cost,
    /// and when it last had one. A start and a stop clear the first.
    pub cost_asked_at: Option<i64>,
    pub cost_read_at: Option<i64>,
    /// The month, `YYYY-MM`, the person was last told in that the service's
    /// figure and yard's count differ.
    pub differs_told_in: Option<String>,
    /// The price last read does not let the machine run: none was stated, or
    /// one above the yes.
    pub no_price: bool,
}

/// The last capacity reported by a machine's worker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MachineCapacity {
    pub lanes: Option<u32>,
    pub repos: Vec<String>,
    pub system: Option<String>,
}

/// The UTC date of `at`, in milliseconds, as `YYYY-MM-DD`: its first seven
/// letters are the month a cost is kept under.
pub fn utc_date(at: i64) -> String {
    let (year, month, day) =
        super::commitments::civil_from_days(at.div_euclid(24 * 60 * 60 * 1000));
    format!("{year:04}-{month:02}-{day:02}")
}

fn machine_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<RentedMachine> {
    Ok(RentedMachine {
        id: row.get(0)?,
        host: row.get(1)?,
        service: row.get(2)?,
        service_id: row.get(3)?,
        label: row.get(4)?,
        wanted: row.get(5)?,
        why: row.get(6)?,
        setup_step: row.get(7)?,
        leaving_step: row.get(8)?,
        question: row.get(9)?,
        size: row.get(10)?,
        hourly_price: row.get(11)?,
        storage_price: row.get(12)?,
        plan: row.get(13)?,
        monthly_limit: row.get(14)?,
        gone: row.get(15)?,
    })
}

impl Store {
    /// Create a new machine and copy the yes. The id is assigned by the store.
    pub fn create_rented_machine(&self, m: &RentedMachine) -> Result<i64, StoreError> {
        self.conn.execute("INSERT INTO rented_machines (host, service, service_id, label, wanted, why, setup_step, leaving_step, question, size, hourly_price, storage_price, plan, monthly_limit, gone) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)", params![m.host, m.service, m.service_id, m.label, m.wanted, m.why, m.setup_step, m.leaving_step, m.question, m.size, m.hourly_price, m.storage_price, m.plan, m.monthly_limit, m.gone])?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Read one machine, including a deleted or vanished machine.
    pub fn rented_machine(&self, id: i64) -> Result<Option<RentedMachine>, StoreError> {
        Ok(self.conn.query_row("SELECT id, host, service, service_id, label, wanted, why, setup_step, leaving_step, question, size, hourly_price, storage_price, plan, monthly_limit, gone FROM rented_machines WHERE id = ?1", [id], machine_row).optional()?)
    }

    /// Read every machine associated with a host, including history.
    pub fn rented_machines_for_host(&self, host: &str) -> Result<Vec<RentedMachine>, StoreError> {
        let mut s = self.conn.prepare("SELECT id, host, service, service_id, label, wanted, why, setup_step, leaving_step, question, size, hourly_price, storage_price, plan, monthly_limit, gone FROM rented_machines WHERE host = ?1 ORDER BY id")?;
        Ok(s.query_map([host], machine_row)?
            .collect::<Result<_, _>>()?)
    }

    /// The machine of `host` that is not gone. A host has at most one.
    pub fn live_rented_machine(&self, host: &str) -> Result<Option<RentedMachine>, StoreError> {
        Ok(self.conn.query_row("SELECT id, host, service, service_id, label, wanted, why, setup_step, leaving_step, question, size, hourly_price, storage_price, plan, monthly_limit, gone FROM rented_machines WHERE host = ?1 AND gone = 0", [host], machine_row).optional()?)
    }

    /// Every machine that is not gone, by host.
    pub fn live_rented_machines(&self) -> Result<Vec<RentedMachine>, StoreError> {
        let mut s = self.conn.prepare("SELECT id, host, service, service_id, label, wanted, why, setup_step, leaving_step, question, size, hourly_price, storage_price, plan, monthly_limit, gone FROM rented_machines WHERE gone = 0 ORDER BY host")?;
        Ok(s.query_map([], machine_row)?.collect::<Result<_, _>>()?)
    }

    /// Change operational facts, without changing the yes. A yes to delete the
    /// machine stands, whatever a caller that read the row before it writes.
    pub fn update_rented_machine(&self, m: &RentedMachine) -> Result<(), StoreError> {
        let n = self.conn.execute("UPDATE rented_machines SET service_id = ?2, wanted = CASE wanted WHEN 'deleted' THEN wanted ELSE ?3 END, why = CASE wanted WHEN 'deleted' THEN why ELSE ?4 END, setup_step = ?5, leaving_step = ?6, gone = ?7 WHERE id = ?1", params![m.id, m.service_id, m.wanted, m.why, m.setup_step, m.leaving_step, m.gone])?;
        if n != 1 {
            return Err(rusqlite::Error::QueryReturnedNoRows.into());
        }
        Ok(())
    }

    /// A newly approved yes replaces the old terms explicitly.
    pub fn update_machine_yes(&self, m: &RentedMachine) -> Result<(), StoreError> {
        let n = self.conn.execute("UPDATE rented_machines SET question = ?2, size = ?3, hourly_price = ?4, storage_price = ?5, plan = ?6, monthly_limit = ?7 WHERE id = ?1", params![m.id, m.question, m.size, m.hourly_price, m.storage_price, m.plan, m.monthly_limit])?;
        if n != 1 {
            return Err(rusqlite::Error::QueryReturnedNoRows.into());
        }
        Ok(())
    }

    /// Write the intent before sending; SQLite refuses a second open intent.
    pub fn begin_machine_op(
        &self,
        machine: i64,
        operation: &str,
        key: &str,
        sent_at: i64,
    ) -> Result<i64, StoreError> {
        self.conn.execute("INSERT INTO machine_ops (machine, operation, operation_key, sent_at) VALUES (?1, ?2, ?3, ?4)", params![machine, operation, key, sent_at])?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Record an answer on the intent, not on a separate row.
    pub fn answer_machine_op(&self, id: i64, answer: &str, at: i64) -> Result<(), StoreError> {
        let n = self.conn.execute(
            "UPDATE machine_ops SET answer = ?2, answered_at = ?3 WHERE id = ?1 AND answer IS NULL",
            params![id, answer, at],
        )?;
        if n != 1 {
            return Err(rusqlite::Error::QueryReturnedNoRows.into());
        }
        Ok(())
    }

    /// Keep what the service charges for a start on the `make` or `start` that
    /// has no answer yet, if there is one. The highest `charge` seen while it
    /// is open stays: which one the service took is not known.
    pub fn note_start_charge(&self, machine: i64, charge: f64) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE machine_ops SET start_charge = MAX(COALESCE(start_charge, 0), ?2)
             WHERE machine = ?1 AND answer IS NULL AND operation IN ('make', 'start')",
            params![machine, charge],
        )?;
        Ok(())
    }

    /// What the machine's starts in `[from, until)` were charged, each at the
    /// charge kept with it, or `unknown` where none was: a call with no answer
    /// counts, a refused one does not.
    pub fn machine_start_charges(
        &self,
        machine: i64,
        from: i64,
        until: i64,
        unknown: f64,
    ) -> Result<f64, StoreError> {
        Ok(self.conn.query_row(
            "SELECT TOTAL(COALESCE(start_charge, ?4)) FROM machine_ops
             WHERE machine = ?1 AND operation IN ('make', 'start')
             AND sent_at >= ?2 AND sent_at < ?3 AND (answer IS NULL OR answer NOT LIKE 'refused%')",
            params![machine, from, until, unknown],
            |r| r.get(0),
        )?)
    }

    /// Read a machine's operations in send order, including any open intent.
    pub fn machine_ops(&self, machine: i64) -> Result<Vec<MachineOp>, StoreError> {
        let mut s = self.conn.prepare("SELECT id, machine, operation, operation_key, sent_at, answer, answered_at FROM machine_ops WHERE machine = ?1 ORDER BY id")?;
        Ok(s.query_map([machine], |r| {
            Ok(MachineOp {
                id: r.get(0)?,
                machine: r.get(1)?,
                operation: r.get(2)?,
                key: r.get(3)?,
                sent_at: r.get(4)?,
                answer: r.get(5)?,
                answered_at: r.get(6)?,
            })
        })?
        .collect::<Result<_, _>>()?)
    }

    /// The operation whose answer is not known, if there is one.
    pub fn open_machine_op(&self, machine: i64) -> Result<Option<MachineOp>, StoreError> {
        Ok(self
            .machine_ops(machine)?
            .into_iter()
            .find(|op| op.answer.is_none()))
    }

    /// What the pass remembers of a machine; nothing yet reads as the default.
    pub fn machine_watch(&self, machine: i64) -> Result<MachineWatch, StoreError> {
        let state: Option<String> = self
            .conn
            .query_row(
                "SELECT state FROM machine_watch WHERE machine = ?1",
                [machine],
                |r| r.get(0),
            )
            .optional()?;
        Ok(match state {
            Some(state) => serde_json::from_str(&state)?,
            None => MachineWatch::default(),
        })
    }

    pub fn put_machine_watch(&self, machine: i64, watch: &MachineWatch) -> Result<(), StoreError> {
        let state = serde_json::to_string(watch)?;
        self.conn.execute("INSERT INTO machine_watch (machine, state) VALUES (?1, ?2) ON CONFLICT(machine) DO UPDATE SET state = excluded.state", params![machine, state])?;
        Ok(())
    }

    /// The open running span and its hourly price.
    pub fn open_machine_run(&self, machine: i64) -> Result<Option<(i64, f64)>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT id, hourly_price FROM machine_runs WHERE machine = ?1 AND ended_at IS NULL",
                [machine],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }

    /// When a machine was last used: its host's last job start since the
    /// machine first ran, else that first run. `None` if it never ran.
    pub fn machine_last_used(&self, machine: i64) -> Result<Option<i64>, StoreError> {
        Ok(self.conn.query_row("SELECT MAX(first, COALESCE((SELECT MAX(jobs.started_at) FROM jobs JOIN runs ON runs.id = jobs.run_id JOIN rented_machines ON rented_machines.host = runs.host WHERE rented_machines.id = ?1), first)) FROM (SELECT MIN(started_at) AS first FROM machine_runs WHERE machine = ?1)", [machine], |r| r.get(0))?)
    }

    /// Every service, host and label yard has ever rented under.
    pub fn machine_labels(&self) -> Result<Vec<(String, String, String)>, StoreError> {
        let mut s = self
            .conn
            .prepare("SELECT DISTINCT service, host, label FROM rented_machines ORDER BY host")?;
        Ok(s.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<_, _>>()?)
    }

    /// Begin a span at the send time, with the price then in force.
    pub fn begin_machine_run(&self, machine: i64, at: i64, price: f64) -> Result<i64, StoreError> {
        self.conn.execute(
            "INSERT INTO machine_runs (machine, started_at, hourly_price) VALUES (?1, ?2, ?3)",
            params![machine, at, price],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Close a span when the machine stops or its price changes.
    pub fn end_machine_run(&self, id: i64, at: i64) -> Result<(), StoreError> {
        let n = self.conn.execute(
            "UPDATE machine_runs SET ended_at = ?2 WHERE id = ?1 AND ended_at IS NULL",
            params![id, at],
        )?;
        if n != 1 {
            return Err(rusqlite::Error::QueryReturnedNoRows.into());
        }
        Ok(())
    }

    /// Split a running span on a price change, atomically.
    pub fn change_machine_run_price(
        &self,
        machine: i64,
        run: i64,
        at: i64,
        price: f64,
    ) -> Result<i64, StoreError> {
        self.atomically(|| {
            let n = self.conn.execute("UPDATE machine_runs SET ended_at = ?3 WHERE id = ?1 AND machine = ?2 AND ended_at IS NULL", params![run, machine, at])?;
            if n != 1 { return Err(StoreError::from(rusqlite::Error::QueryReturnedNoRows)); }
            self.begin_machine_run(machine, at, price)
        })
    }

    /// Return spans clipped to the UTC interval [from, until), without pricing them.
    /// An empty or reversed interval returns no spans.
    pub fn machine_runs_between(
        &self,
        machine: i64,
        from: i64,
        until: i64,
    ) -> Result<Vec<MachineRun>, StoreError> {
        if from >= until {
            return Ok(Vec::new());
        }
        let mut s = self.conn.prepare("SELECT id, machine, MAX(started_at, ?2), MIN(COALESCE(ended_at, ?3), ?3), hourly_price FROM machine_runs WHERE machine = ?1 AND started_at < ?3 AND (ended_at IS NULL OR ended_at > ?2) ORDER BY started_at, id")?;
        Ok(s.query_map(params![machine, from, until], |r| {
            Ok(MachineRun {
                id: r.get(0)?,
                machine: r.get(1)?,
                started_at: r.get(2)?,
                ended_at: r.get(3)?,
                hourly_price: r.get(4)?,
            })
        })?
        .collect::<Result<_, _>>()?)
    }

    /// Save the service's figure and notification state for a UTC month.
    pub fn put_machine_cost(&self, machine: i64, cost: &MachineCost) -> Result<(), StoreError> {
        self.conn.execute("INSERT INTO machine_costs (machine, month, service_cost, told) VALUES (?1, ?2, ?3, ?4) ON CONFLICT(machine, month) DO UPDATE SET service_cost = excluded.service_cost, told = excluded.told", params![machine, cost.month, cost.service_cost, cost.told])?;
        Ok(())
    }

    /// Read the figure and notification state, if recorded.
    pub fn machine_cost(
        &self,
        machine: i64,
        month: &str,
    ) -> Result<Option<MachineCost>, StoreError> {
        Ok(self.conn.query_row("SELECT month, service_cost, told FROM machine_costs WHERE machine = ?1 AND month = ?2", params![machine, month], |r| Ok(MachineCost { month: r.get(0)?, service_cost: r.get(1)?, told: r.get(2)? })).optional()?)
    }

    /// Save the last reported placement facts, retaining them across sleep.
    pub fn put_machine_capacity(
        &self,
        machine: i64,
        capacity: &MachineCapacity,
    ) -> Result<(), StoreError> {
        let repos = serde_json::to_string(&capacity.repos)?;
        self.conn.execute("INSERT INTO machine_host_capacity (machine, lanes, repos, system) VALUES (?1, ?2, ?3, ?4) ON CONFLICT(machine) DO UPDATE SET lanes = excluded.lanes, repos = excluded.repos, system = excluded.system", params![machine, capacity.lanes, repos, capacity.system])?;
        Ok(())
    }

    /// Read the last reported placement facts.
    pub fn machine_capacity(&self, machine: i64) -> Result<Option<MachineCapacity>, StoreError> {
        let row: Option<(Option<u32>, String, Option<String>)> = self
            .conn
            .query_row(
                "SELECT lanes, repos, system FROM machine_host_capacity WHERE machine = ?1",
                [machine],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        row.map(|(lanes, repos, system)| {
            Ok(MachineCapacity {
                lanes,
                repos: serde_json::from_str(&repos)?,
                system,
            })
        })
        .transpose()
    }
}
