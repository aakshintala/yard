//! Resumable creation of a rented lane host (machines.md section 1).
//!
//! Edit it for: the recorded creation intent, recovery of its answer, two
//! machines with one label, and stopping a machine. The steps run on the
//! machine once it is made are in `setup/steps.rs` and `setup/join.rs`.
//! The pass (`pass/setting_up.rs`) calls this, one look per machine at a time,
//! and only for a machine row created from the owner's recorded yes.

use crate::ports::rental::{Failure, Machine, Make, Rental, State};
use crate::store::machine_asks::{ASLEEP, UP};
use crate::store::machines::{MachineOp, RentedMachine};
use crate::store::{Store, StoreError};

use super::cost::{Money, note_facts};

pub mod join;
#[cfg(test)]
pub(super) mod join_tests;
pub mod network;
pub mod steps;
#[cfg(test)]
mod tests;

/// `setup_step` of a machine that is made and has passed no step yet. Once it
/// has passed the last one the field is empty: the host is set up.
pub(crate) const MADE: &str = "made";
/// A finished machine is reserved while its wake checks run.
pub(crate) const WAKE_CHECK: &str = "wake-check";
/// The start of the `why` of a machine yard gave up setting up. The step and
/// its last error line follow.
pub(crate) const STOPPED_AT: &str = "setup stopped at step ";

/// The start of the operations that count one step's failures.
pub(crate) const SETUP_OP: &str = "setup:";

/// Whether `why` says setup, or the two steps after a wake, gave up: yard
/// does not go on until a person says so with `yard host rent`.
pub(crate) fn setup_stopped(why: &str) -> bool {
    why.starts_with(STOPPED_AT)
}

/// The start of the operation that stops a second machine with our label. Its
/// id follows.
const STOP_OTHER: &str = "stop-other:";
/// Yard stops the jobs 10 minutes before the money ends, so less is no use.
const LEAST_RUN_SECS: u64 = 600;

#[derive(Debug)]
pub enum SetupError {
    Store(StoreError),
    Rental(Failure),
    MissingMachine,
    InvalidIntent,
    /// The price or plan is unreadable, or above the yes.
    TermsChanged,
    /// This month's limit leaves too little to run the machine.
    LimitReached,
    /// The service allows less than the worker lease plus 10 minutes.
    DeadlineTooShort,
    Random,
    /// The worker token could not be made.
    Token(String),
}

impl From<StoreError> for SetupError {
    fn from(value: StoreError) -> Self {
        Self::Store(value)
    }
}
impl From<Failure> for SetupError {
    fn from(value: Failure) -> Self {
        Self::Rental(value)
    }
}

/// The machine yard keeps, and what the person must be asked about.
#[derive(Debug)]
pub struct Created {
    pub machine: Machine,
    /// Ids of other machines with this label. Yard stops them and asks the
    /// person to have them deleted; it never deletes one by itself.
    pub duplicates: Vec<String>,
}

fn millis(now: u64) -> i64 {
    i64::try_from(now.saturating_mul(1000)).unwrap_or(i64::MAX)
}

fn random_key() -> Result<String, SetupError> {
    let mut bytes = [0u8; 16];
    getrandom_02::getrandom(&mut bytes).map_err(|_| SetupError::Random)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

fn close_run(store: &Store, id: i64, at: i64) -> Result<(), StoreError> {
    match store.open_machine_run(id)? {
        Some((run, _)) => store.end_machine_run(run, at),
        None => Ok(()),
    }
}

/// Make or recover the one machine covered by a stored yes. `now` is Unix
/// seconds and `lease` is the worker lease in seconds. The deadline is fixed
/// in the intent, so a restart cannot silently extend the first deadline.
/// Calls for a machine must be serialized, including across service restarts.
pub fn create(
    store: &Store,
    rental: &dyn Rental,
    id: i64,
    now: u64,
    lease: u64,
    disk_gb: Option<u64>,
) -> Result<Created, SetupError> {
    let mut row = store
        .rented_machine(id)?
        .ok_or(SetupError::MissingMachine)?;
    // Also after a refused make: only a person's word goes on with that.
    if row.gone || row.question.is_empty() || row.wanted != UP {
        return Err(SetupError::InvalidIntent);
    }
    let ops = store.machine_ops(id)?;
    let mut open = ops.iter().find(|op| op.answer.is_none());
    if open.is_some_and(|op| op.operation != "make" && !op.operation.starts_with(STOP_OTHER)) {
        return Err(SetupError::InvalidIntent);
    }
    // A label is authoritative even when the response to make was lost.
    let mut found = rental.find(&row.label)?;
    let keep = match &row.service_id {
        Some(recorded) => Some(rental.read(recorded)?),
        None => {
            // The oldest first; one with no known age is never taken as older.
            found.sort_by(|a, b| {
                (a.created.is_none(), &a.created, &a.id).cmp(&(
                    b.created.is_none(),
                    &b.created,
                    &b.id,
                ))
            });
            found.first().cloned()
        }
    };
    if let Some(machine) = keep {
        store.atomically(|| {
            if row.service_id.is_none() {
                row.service_id = Some(machine.id.clone());
                row.setup_step = Some(MADE.into());
                store.update_rented_machine(&row)?;
            }
            if let Some(op) = open.filter(|op| op.operation == "make") {
                store.answer_machine_op(op.id, "created", millis(now))?;
                open = None;
            }
            if machine.state == State::Stopped {
                // Its cost ends at the read that says so.
                close_run(store, id, millis(now))?;
            } else if store.open_machine_run(id)?.is_none() {
                store.begin_machine_run(id, millis(now), row.hourly_price)?;
            }
            Ok::<_, StoreError>(())
        })?;
        found.retain(|other| other.id != machine.id);
        stop_others(store, rental, id, now, open, &found)?;
        return Ok(Created {
            machine,
            duplicates: found.into_iter().map(|other| other.id).collect(),
        });
    }
    let price = rental.price_details(&row.size)?;
    let allowed = |current: Option<f64>, approved: f64| {
        current.is_some_and(|v| {
            v.is_finite() && v >= 0.0 && approved.is_finite() && approved >= 0.0 && v <= approved
        })
    };
    if !allowed(price.hourly, row.hourly_price)
        || !allowed(price.stopped_monthly, row.storage_price)
        || price.plan.as_deref() != Some(row.plan.as_str())
    {
        return Err(SetupError::TermsChanged);
    }
    let intent = match open {
        Some(op) => {
            let intent = Intent::read(op)?;
            if intent.disk_gb != disk_gb {
                return Err(SetupError::InvalidIntent);
            }
            if intent.deadline > now {
                Some(intent)
            } else {
                // No machine carries the label, and the service would have
                // stopped one at its deadline. The time until then counts.
                store.atomically(|| {
                    store.answer_machine_op(op.id, "expired", millis(now))?;
                    close_run(store, id, millis(intent.deadline))
                })?;
                None
            }
        }
        None => None,
    };
    let intent = match intent {
        Some(intent) => intent,
        None => {
            let deadline = first_deadline(store, rental, &row, now, lease)?;
            let disk = disk_gb.map_or_else(|| "none".to_string(), |d| d.to_string());
            let key = format!("{}-{deadline}-{disk}", random_key()?);
            // The cost counts from the send, so a lost answer counts too.
            let op = store.atomically(|| {
                store.begin_machine_run(id, millis(now), row.hourly_price)?;
                // The pass keeps the machine within it from its first look on.
                let mut watch = store.machine_watch(id)?;
                watch.deadline = Some(millis(deadline));
                note_facts(&mut watch, &rental.facts());
                store.put_machine_watch(id, &watch)?;
                let op = store.begin_machine_op(id, "make", &key, millis(now))?;
                store.note_start_charge(id, watch.start_charge)?;
                Ok::<_, StoreError>(op)
            })?;
            Intent {
                op,
                key,
                deadline,
                disk_gb,
            }
        }
    };
    let made = rental.make(&Make {
        name: row.host.clone(),
        label: row.label.clone(),
        size: row.size.clone(),
        disk_gb,
        key: intent.key,
        deadline: intent.deadline,
    });
    match made {
        Ok(machine) => {
            row.service_id = Some(machine.id.clone());
            row.setup_step = Some(MADE.into());
            store.atomically(|| {
                store.update_rented_machine(&row)?;
                store.answer_machine_op(intent.op, "created", millis(now))
            })?;
            Ok(Created {
                machine,
                duplicates: Vec::new(),
            })
        }
        Err(failure) => {
            if let Failure::Refused(words) = &failure {
                // Only a refused call counts nothing: its span ends where it began.
                let sent = store
                    .machine_ops(id)?
                    .into_iter()
                    .find(|op| op.id == intent.op)
                    .map_or(millis(now), |op| op.sent_at);
                row.wanted = ASLEEP.into();
                row.why = format!("{STOPPED_AT}make: {words}");
                store.atomically(|| {
                    store.update_rented_machine(&row)?;
                    store.answer_machine_op(intent.op, "refused", millis(now))?;
                    close_run(store, id, sent)
                })?;
            }
            Err(failure.into())
        }
    }
}

/// A `make` as it was first sent, read back from its row's key.
struct Intent {
    op: i64,
    key: String,
    deadline: u64,
    disk_gb: Option<u64>,
}

impl Intent {
    fn read(op: &MachineOp) -> Result<Intent, SetupError> {
        let [_, deadline, disk] = op.key.split('-').collect::<Vec<_>>()[..] else {
            return Err(SetupError::InvalidIntent);
        };
        let number = |text: &str| text.parse().map_err(|_| SetupError::InvalidIntent);
        Ok(Intent {
            op: op.id,
            key: op.key.clone(),
            deadline: number(deadline)?,
            disk_gb: match disk {
                "none" => None,
                disk => Some(number(disk)?),
            },
        })
    }
}

/// The lease plus 10 minutes from now, or as far as this month's money goes.
fn first_deadline(
    store: &Store,
    rental: &dyn Rental,
    row: &RentedMachine,
    now: u64,
    lease: u64,
) -> Result<u64, SetupError> {
    let facts = rental.facts();
    let wanted = lease.checked_add(600).ok_or(SetupError::InvalidIntent)?;
    // A free trial allows less than the service does.
    if rental.longest_deadline()?.is_none_or(|max| wanted > max) {
        return Err(SetupError::DeadlineTooShort);
    }
    let mut watch = store.machine_watch(row.id)?;
    note_facts(&mut watch, &facts);
    let money = Money::read(store, row, &watch, row.monthly_limit, millis(now))?.after_start();
    let affordable = ((money.lasts_until() - millis(now)) / 1000) as u64;
    if affordable < LEAST_RUN_SECS {
        return Err(SetupError::LimitReached);
    }
    now.checked_add(wanted.min(affordable))
        .ok_or(SetupError::InvalidIntent)
}

/// Stop every other machine that carries our label, one recorded operation at
/// a time. `found` was read after `open` was sent, so it says what became of it.
fn stop_others(
    store: &Store,
    rental: &dyn Rental,
    id: i64,
    now: u64,
    open: Option<&MachineOp>,
    found: &[Machine],
) -> Result<(), SetupError> {
    if let Some(op) = open {
        store.answer_machine_op(op.id, "read", millis(now))?;
    }
    for other in found {
        if matches!(
            other.state,
            State::Stopping | State::Stopped | State::Deleting
        ) {
            continue;
        }
        let name = format!("{STOP_OTHER}{}", other.id);
        let op = store.begin_machine_op(id, &name, &random_key()?, millis(now))?;
        match rental.stop(&other.id) {
            Ok(_) | Err(Failure::Gone) => store.answer_machine_op(op, "stopping", millis(now))?,
            Err(failure) => {
                if matches!(failure, Failure::Refused(_)) {
                    store.answer_machine_op(op, "refused", millis(now))?;
                }
                return Err(failure.into());
            }
        }
    }
    Ok(())
}

/// Stop the machine, or go on with a stop already sent. `true` once the
/// service says `stopped`, which is what ends the cost.
fn stop(
    store: &Store,
    rental: &dyn Rental,
    row: &RentedMachine,
    now: u64,
) -> Result<bool, SetupError> {
    let machine = row.service_id.as_deref().ok_or(SetupError::InvalidIntent)?;
    let open = store
        .machine_ops(row.id)?
        .into_iter()
        .find(|op| op.answer.is_none());
    if open.as_ref().is_some_and(|op| op.operation != "stop") {
        return Err(SetupError::InvalidIntent);
    }
    let settle = |op: Option<i64>, answer: &str| {
        store.atomically(|| {
            // A stop is recorded even when none had to be sent: the setup
            // steps count their failures from it.
            let op = match op {
                Some(op) => Some(op),
                None => {
                    let ops = store.machine_ops(row.id)?;
                    match ops.last() {
                        Some(last) if last.operation == "stop" => None,
                        _ => {
                            let at = millis(now);
                            Some(store.begin_machine_op(row.id, "stop", "not-sent", at)?)
                        }
                    }
                }
            };
            if let Some(op) = op {
                store.answer_machine_op(op, answer, millis(now))?;
            }
            close_run(store, row.id, millis(now))
        })
    };
    let mut op = open.map(|op| op.id);
    let mut read = rental.read(machine);
    if let Ok(up) = &read
        && !matches!(up.state, State::Stopping | State::Stopped | State::Deleting)
    {
        let sent = match op {
            Some(op) => op,
            None => store.begin_machine_op(row.id, "stop", &random_key()?, millis(now))?,
        };
        op = Some(sent);
        read = rental.stop(machine);
        if matches!(read, Err(Failure::Refused(_))) {
            store.answer_machine_op(sent, "refused", millis(now))?;
        }
    }
    match read {
        Ok(read) if read.state == State::Stopped => {
            settle(op, "stopped")?;
            Ok(true)
        }
        Ok(_) => Ok(false),
        Err(failure) => {
            if matches!(failure, Failure::Gone) {
                settle(op, "gone")?;
            }
            Err(failure.into())
        }
    }
}
