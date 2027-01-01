//! The pass over rented machines (machines.md section 3, and section 4 "A
//! machine nobody remembers"): it reads each machine at its service, judges it
//! against what yard wants, and does the one next thing.
//!
//! Edit it for: what yard does when a machine sleeps, stops, fails, vanishes
//! or is forgotten, and how its deadline is kept. Every row of the table
//! "Asleep, waking or dead" is a case of [`judge`]. Sleeping when idle and
//! waking for a ticket are in `pass/idle.rs`, machines nobody remembers in
//! `pass/forgotten.rs`, stopped ones in `pass/stopped.rs`, the monthly limit in
//! `pass/spend.rs`, and leaving, which deletes a machine, in `pass/leave.rs`.
//! Setting a machine up is in `pass/setting_up.rs`, and its steps in
//! `machines/setup/`. What runs the pass, one thread for each machine, is in
//! `machines/watcher.rs`.

mod forgotten;
pub(super) mod idle;
mod leave;
mod setting_up;
mod spend;
mod stopped;

pub(crate) use idle::start_was_refused;
pub(crate) use setting_up::SettingUp;

use std::sync::Arc;
use std::time::Duration;

use crate::config::{Config, shown_host};
use crate::dispatcher::sleeping;
use crate::ports::network::PrivateNetwork;
use crate::ports::rental::{Failure, Machine, Rental, State};
use crate::service::{Shared, hosts};
use crate::store::Revoke;
use crate::store::alerts::{ANY_REMOTE, AlertKind, Raise};
use crate::store::cards::{Card, host_back, host_card};
use crate::store::machine_asks::{ASLEEP, DELETED, RentAsk, UP, dollars};
use crate::store::machines::{MachineCapacity, MachineWatch, RentedMachine, utc_date};
use crate::store::{KeepItem, Labels, Store, StoreError};
use crate::types::{TicketId, Timestamp};

use super::asks::{Asks, SLEEP_WHEN_DONE};
use super::cost;
use super::setup::{SETUP_OP, WAKE_CHECK};

const MINUTE: i64 = 60 * 1000;
const DAY: i64 = 24 * 60 * MINUTE;
/// How often a deadline moves, how much it adds to the lease, how long a stop
/// or a wake may take, and how long before an old deadline yard stops first.
const TEN_MINUTES: i64 = 10 * MINUTE;
/// How long a runner has to stop its build daemons and flush the disk.
const PREPARE_LIMIT: i64 = 2 * MINUTE;
/// Two unasked stops this close hold the machine.
const HOUR: i64 = 60 * MINUTE;
/// How long before the service drops a stopped disk yard wakes the machine.
const DISK_MARGIN_DAYS: i64 = 5;
const UNUSED_DAYS: i64 = 30;
/// Stops of a machine that stays up before the person is told.
const STOP_TRIES: u32 = 3;
/// The wait after a `Busy` that names none.
const BUSY_WAIT: i64 = MINUTE;

/// Why a machine is up when only its disk needs it.
pub(crate) const KEEP_DISK: &str = "woken to keep its disk";
/// Why a machine found under a label with no record is asleep.
const NO_RECORD: &str = "yard had no record of it";
const PRICE_UP: &str = "its price went up";

/// What stops a pass: the store, or a command that changed the machine while
/// the pass talked to its service. The next pass starts from the new state.
#[derive(Debug, thiserror::Error)]
pub(crate) enum PassError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("its record changed meanwhile")]
    Changed,
}

/// What [`judge`] reads.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Seen<'a> {
    pub wanted_up: bool,
    pub service: Result<State, &'a Failure>,
    pub connected: bool,
    /// It has started since it was wanted up.
    pub started: bool,
    /// How long it has been up: since it was wanted up, or since yard last
    /// asked it to stop.
    pub up_for: i64,
}

/// One row of the table "Asleep, waking or dead", or a state it takes as given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reading {
    Asleep,
    /// Wanted asleep and on its way there.
    Stopping,
    /// Up for ten minutes with nobody asking.
    CostsMoney,
    /// Wanted up and never started.
    NotStarted,
    Waking,
    Up,
    /// Up with no worker for ten minutes.
    Down,
    StoppedUnasked,
    Failed,
    Lost,
    /// The worker is there, and the service has not said the machine is gone.
    Late,
    Unknown,
}

/// Machines.md section 3, "Asleep, waking or dead". A state the service does
/// not name plainly is never guessed at.
pub(crate) fn judge(seen: Seen<'_>) -> Reading {
    let long = seen.up_for >= TEN_MINUTES;
    match (seen.wanted_up, seen.service, seen.connected) {
        (false, Ok(State::Stopped), _) => Reading::Asleep,
        (false, Ok(State::Starting | State::Up | State::Stopping), _) if long => {
            Reading::CostsMoney
        }
        (false, Ok(State::Starting | State::Up | State::Stopping), _) => Reading::Stopping,
        (true, Ok(State::Starting | State::Up), true) => Reading::Up,
        (true, Ok(State::Starting), false) => Reading::Waking,
        (true, Ok(State::Up | State::Stopping), false) if long => Reading::Down,
        (true, Ok(State::Up | State::Stopping), false) => Reading::Waking,
        (true, Ok(State::Stopped), false) if seen.started => Reading::StoppedUnasked,
        (true, Ok(State::Stopped), false) => Reading::NotStarted,
        (_, Ok(State::Failed), false) => Reading::Failed,
        (_, Err(Failure::Gone), _) => Reading::Lost,
        (_, _, true) => Reading::Late,
        (_, _, false) => Reading::Unknown,
    }
}

/// Why nothing may be spent on a machine now.
enum Unpriced {
    Unread,
    Higher(f64),
}

/// What became of a `start`.
enum Start {
    Sent,
    /// Busy, held back or unanswered: a later pass tries again.
    Later,
    Refused(String),
}

/// Stops the jobs under these keys of a ticket on a host whose worker is there.
pub(crate) type StopJobs<'a> = &'a dyn Fn(TicketId, &[String]) -> Result<(), String>;

/// Has the runner of a host stop its build daemons and flush the disk, and
/// waits for it no longer than this.
pub(crate) type Prepare<'a> = &'a dyn Fn(&str, Duration) -> Result<(), String>;

/// One look at one machine. No lock and no transaction is held while a
/// service is asked.
pub(crate) struct Pass<'a> {
    pub store: &'a Store,
    pub config: &'a Config,
    pub shared: &'a Shared,
    pub rental: &'a dyn Fn(&str) -> Option<Arc<dyn Rental>>,
    pub network: Option<Arc<dyn PrivateNetwork>>,
    pub stop_jobs: StopJobs<'a>,
    pub prepare: Prepare<'a>,
    /// `None` where no machine is set up, as in most tests.
    pub setup: Option<&'a SettingUp>,
    pub now: i64,
}

/// The machine under the pass: its row as the pass last read or wrote it.
struct Look<'a> {
    pass: &'a Pass<'a>,
    rental: Arc<dyn Rental>,
    row: RentedMachine,
    watch: MachineWatch,
    id: String,
}

fn said(failure: &Failure) -> String {
    match failure {
        Failure::Refused(why) => format!("refused: {why}"),
        Failure::Busy(_) => "busy".into(),
        Failure::Gone => "gone".into(),
        Failure::NoAnswer => "no answer".into(),
    }
}

fn state_of(answer: &Result<Machine, Failure>) -> Result<State, Failure> {
    match answer {
        Ok(machine) => Ok(machine.state),
        Err(failure) => Err(failure.clone()),
    }
}

fn no_answer<T>(_: Option<T>) -> Result<Machine, Failure> {
    Err(Failure::NoAnswer)
}

impl Pass<'_> {
    /// Look at `host`'s machine once, and do the next thing it needs.
    pub(crate) fn look(&self, host: &str) -> Result<(), PassError> {
        let Some(row) = self.store.live_rented_machine(host)? else {
            return Ok(());
        };
        if row.leaving_step.is_some() || row.wanted == DELETED {
            let watch = self.store.machine_watch(row.id)?;
            return self.leave(row, watch);
        }
        let Some(id) = row.service_id.clone() else {
            return self.make(row);
        };
        let watch = self.store.machine_watch(row.id)?;
        let Some(rental) = (self.rental)(&row.service) else {
            return self.no_service(row, watch);
        };
        Look {
            pass: self,
            rental,
            row,
            watch,
            id,
        }
        .step()
    }

    /// A machine whose service the config no longer sets up can't be read,
    /// stopped or deleted by yard: only the person can.
    fn no_service(&self, row: RentedMachine, mut watch: MachineWatch) -> Result<(), PassError> {
        let host = shown_host(&row.host);
        self.tell(
            &row.host,
            "service",
            format!(
                "Yard can't reach {host}'s machine: {} is not set up",
                row.service
            ),
            "It may still run and cost money.",
            "Set the rental service up again, or stop the machine at the service.",
        )?;
        watch.no_answer_since.get_or_insert(self.now);
        Ok(self.store.put_machine_watch(row.id, &watch)?)
    }

    /// Whether `row` still says what the pass read, inside a transaction.
    fn unchanged(&self, row: &RentedMachine) -> Result<(), PassError> {
        let now = self.store.rented_machine(row.id)?;
        match now.is_some_and(|now| now.wanted == row.wanted && now.why == row.why && !now.gone) {
            true => Ok(()),
            false => Err(PassError::Changed),
        }
    }

    /// Write a changed row, unless a command changed it first.
    fn put_row(
        &self,
        row: &mut RentedMachine,
        change: impl FnOnce(&mut RentedMachine),
    ) -> Result<(), PassError> {
        let mut changed = row.clone();
        change(&mut changed);
        self.store.joined(|| {
            self.unchanged(row)?;
            self.store.update_rented_machine(&changed)?;
            Ok::<_, PassError>(())
        })?;
        *row = changed;
        Ok(())
    }

    fn connected(&self, host: &str) -> bool {
        self.shared.workers.get(host).is_some()
    }

    fn rented_in_config(&self, host: &str) -> bool {
        let host = self.config.hosts.get(host);
        host.is_some_and(|host| host.rented.is_some())
    }

    fn asks(&self) -> Asks<'_> {
        Asks {
            store: self.store,
            config: self.config,
            rental: self.rental,
            // Read from what was last saved: the pass waits for no worker.
            worktree: &|_| Ok(None),
            now: self.now,
        }
    }

    /// Alert about `host`'s machine, once while the alert under `what` is open.
    fn tell(
        &self,
        host: &str,
        what: &str,
        first: String,
        means: &str,
        act: &str,
    ) -> Result<(), StoreError> {
        self.raise(
            format!("machine {host} {what}"),
            Card {
                first,
                means: means.into(),
                act: vec![act.into()],
                ..Card::default()
            },
        )
    }

    fn raise(&self, key: String, card: Card) -> Result<(), StoreError> {
        self.store.raise_alert(Raise {
            kind: AlertKind::Host,
            key,
            card,
            ticket: None,
            subject: None,
            away: Some(ANY_REMOTE.to_string()),
        })?;
        Ok(())
    }

    fn end_told(&self, host: &str, what: &[&str], text: &str) -> Result<(), StoreError> {
        for what in what {
            self.store
                .end_alerts(&format!("machine {host} {what}"), text)?;
        }
        Ok(())
    }
}

impl Look<'_> {
    fn wanted_up(&self) -> bool {
        self.row.wanted == UP
    }

    fn save(&self) -> Result<(), PassError> {
        Ok(self
            .pass
            .store
            .put_machine_watch(self.row.id, &self.watch)?)
    }

    fn put_row(&mut self, change: impl FnOnce(&mut RentedMachine)) -> Result<(), PassError> {
        self.pass.put_row(&mut self.row, change)
    }

    /// Record what yard wants, before the service is asked for it.
    fn want(&mut self, wanted: &str, why: String) -> Result<(), PassError> {
        self.put_row(|row| {
            row.wanted = wanted.into();
            row.why = why;
        })?;
        self.pass
            .shared
            .rest(&self.row.host, sleeping::rests(&self.row));
        self.new_stretch();
        self.save()
    }

    /// Start afresh when what yard wants has changed since the last look.
    fn new_stretch(&mut self) {
        if self.watch.judged.as_deref() == Some(self.row.wanted.as_str()) {
            return;
        }
        let old = std::mem::take(&mut self.watch);
        self.watch = MachineWatch {
            judged: Some(self.row.wanted.clone()),
            started: false,
            up_since: None,
            draining_since: None,
            preparing_since: None,
            prepared: false,
            // A stop sent before a wake is still under way.
            stop_sent_at: old.stop_sent_at.filter(|_| self.wanted_up()),
            stop_tries: 0,
            settled: false,
            recovery: 0,
            idle_since: None,
            passing_since: None,
            down_since: None,
            ..old
        };
    }

    fn tell(&self, what: &str, first: String, means: &str, act: &str) -> Result<(), PassError> {
        let host = &self.row.host;
        Ok(self.pass.tell(host, what, first, means, act)?)
    }

    /// Record the intent, unless the row changed or an earlier call has no
    /// answer yet, and return the operation's id.
    fn begin(&self, operation: &str) -> Result<i64, PassError> {
        let (store, now) = (self.pass.store, self.pass.now);
        store.joined(|| {
            self.pass.unchanged(&self.row)?;
            // A step whose answer was lost gives way: it is done again.
            if let Some(op) = self.open_step()? {
                store.answer_machine_op(op, "dropped", now)?;
            }
            let key = format!("{operation}-{}-{now}", self.row.id);
            let op = store.begin_machine_op(self.row.id, operation, &key, now)?;
            store.note_start_charge(self.row.id, self.watch.start_charge)?;
            Ok(op)
        })
    }

    /// The setup step that has no answer yet.
    fn open_step(&self) -> Result<Option<i64>, PassError> {
        let op = self.pass.store.open_machine_op(self.row.id)?;
        let op = op.filter(|op| op.operation.starts_with(SETUP_OP));
        Ok(op.map(|op| op.id))
    }

    /// Send one changing call: its intent first, its answer on the same row.
    /// A call with no answer leaves the row open for the next look, which
    /// reads before it sends anything.
    fn send(
        &mut self,
        operation: &str,
        call: impl FnOnce(&dyn Rental, &str) -> Result<Machine, Failure>,
    ) -> Result<Result<Machine, Failure>, PassError> {
        let op = self.begin(operation)?;
        let answer = call(self.rental.as_ref(), &self.id);
        self.answered(op, &state_of(&answer))?;
        Ok(answer)
    }

    /// Close `op` with its answer, when it has one.
    fn answered(&mut self, op: i64, answer: &Result<State, Failure>) -> Result<(), PassError> {
        let (store, now) = (self.pass.store, self.pass.now);
        match answer {
            Err(Failure::NoAnswer) => {}
            Err(failure) => store.answer_machine_op(op, &said(failure), now)?,
            Ok(state) => store.answer_machine_op(op, &format!("{state:?}").to_lowercase(), now)?,
        }
        if let Err(Failure::Busy(wait)) = answer {
            let wait = setting_up::busy_for(*wait);
            self.watch.retry_at = Some(now.saturating_add(wait));
        }
        Ok(())
    }

    /// A start took effect. Saved with the answer that says so: once the call
    /// is closed, nothing else tells a stop at the deadline from a machine
    /// that never ran.
    fn has_started(&mut self) -> Result<(), PassError> {
        self.watch.started = true;
        self.watch.cost_asked_at = None;
        if self.watch.recovery == 1 {
            self.watch.recovery = 2;
        }
        self.save()
    }

    fn step(mut self) -> Result<(), PassError> {
        let now = self.pass.now;
        let connected = self.pass.connected(&self.row.host);
        self.keep_capacity()?;
        self.new_stretch();
        cost::note_facts(&mut self.watch, &self.rental.facts());
        // A start with no answer yet may be charged at the price of now.
        let charge = self.watch.start_charge;
        self.pass.store.note_start_charge(self.row.id, charge)?;
        self.forgotten()?;
        let read = self.rental.read(&self.id);
        // Only a missing answer keeps the state unknown; a refusal or a busy
        // service says as little about it.
        let read = match read {
            Err(Failure::Refused(_) | Failure::Busy(_)) => no_answer(None::<()>),
            read => read,
        };
        self.settle(&read)?;
        if read.is_ok() {
            self.read_cost()?;
        }
        // Setup or a person gave it this one; yard must stop its jobs before.
        if self.watch.deadline.is_none() {
            self.watch.deadline = read.as_ref().ok().and_then(Machine::deadline_ms);
        }
        let state = read.as_ref().map(|machine| machine.state);
        if self.row.setup_step.is_some() {
            return self.set_up(&read);
        }
        self.unused()?;
        self.limit_told()?;
        self.note_up(state);
        let since = match self.wanted_up() {
            true => self.watch.up_since,
            false => self.watch.stop_sent_at.or(self.watch.up_since),
        };
        let reading = judge(Seen {
            wanted_up: self.wanted_up(),
            service: state,
            connected,
            started: self.watch.started && self.watch.recovery != 1,
            up_for: since.map_or(0, |since| now - since),
        });
        match state {
            Err(Failure::Gone) => self.watch.no_answer_since = None,
            Ok(State::Unknown | State::Deleting) | Err(_) => {
                self.watch.no_answer_since.get_or_insert(now);
            }
            Ok(_) => self.watch.no_answer_since = None,
        }
        if connected {
            self.watch.down_since = None;
            self.watch.recovery = 0;
            if self.wanted_up() {
                self.recovered()?;
            }
        }
        let machine = read.as_ref().ok();
        // Up is all a disk needs: it waits for no worker.
        if self.wanted_up() && self.row.why == KEEP_DISK && state == Ok(State::Up) {
            // Work came for it meanwhile: it stays up for that.
            match self.woken_for()? {
                Some(ticket) => self.want(UP, idle::woken_by(ticket))?,
                None => {
                    self.disk_kept()?;
                    return self.save();
                }
            }
        }
        match reading {
            Reading::Asleep => {
                self.asleep(machine)?;
                self.wake_for_work(machine)?;
            }
            Reading::Stopping => self.go_to_sleep(machine)?,
            Reading::CostsMoney => self.stop_again()?,
            Reading::NotStarted => self.first_start(machine)?,
            Reading::Waking => {
                if state == Ok(State::Up) && self.woken()? {
                    return Ok(());
                }
                self.keep_up(machine)?;
            }
            Reading::Up => {
                self.keep_up(machine)?;
                self.sleep_when_idle(machine)?;
            }
            Reading::Down => {
                self.keep_up(machine)?;
                if self.wanted_up() {
                    let up = self.watch.up_since.unwrap_or(now);
                    self.down(up.max(self.worker_down_since()))?;
                    self.sleep_when_idle(machine)?;
                }
            }
            Reading::StoppedUnasked => self.stopped_unasked(machine)?,
            Reading::Failed => self.failed(machine)?,
            Reading::Lost => return self.pass.leave(self.row, self.watch),
            Reading::Late if self.wanted_up() => self.keep_up(None)?,
            Reading::Late if self.row.why != SLEEP_WHEN_DONE => {
                self.jobs_stopped()?;
            }
            Reading::Late => {}
            Reading::Unknown => {
                let since = self.watch.no_answer_since.unwrap_or(now);
                if self.wanted_up() {
                    self.keep_up(None)?;
                }
                self.down(since.max(self.worker_down_since()))?;
            }
        }
        self.save()
    }

    /// Keep what a connected worker says it can run: placement reads it
    /// while the machine sleeps.
    fn keep_capacity(&mut self) -> Result<(), PassError> {
        let store = self.pass.store;
        let worker = self.pass.shared.workers.get(&self.row.host);
        let Some(said) = worker.and_then(|worker| worker.capacity()) else {
            return Ok(());
        };
        self.watch.only_marked = said.only_marked;
        let said = MachineCapacity {
            lanes: said.lanes,
            repos: said.repos,
            system: said.os,
        };
        if store.machine_capacity(self.row.id)?.as_ref() != Some(&said) {
            store.put_machine_capacity(self.row.id, &said)?;
        }
        Ok(())
    }

    /// Close the call whose answer was lost, and the machine's running span,
    /// by what the service says now.
    fn settle(&mut self, read: &Result<Machine, Failure>) -> Result<(), PassError> {
        let store = self.pass.store;
        let state = match read {
            Ok(machine) => Some(machine.state),
            Err(Failure::Gone) => None,
            Err(_) => return Ok(()),
        };
        store.joined(|| self.settle_as(state))
    }

    fn settle_as(&mut self, state: Option<State>) -> Result<(), PassError> {
        let (store, now) = (self.pass.store, self.pass.now);
        let op = store.open_machine_op(self.row.id)?;
        // A setup step is closed by setup, unless the machine stopped under it.
        let op = op.filter(|op| {
            !op.operation.starts_with(SETUP_OP) || matches!(state, Some(State::Stopped) | None)
        });
        if let Some(op) = &op {
            let answer = match state {
                _ if op.operation.starts_with(SETUP_OP) => "dropped".into(),
                Some(state) => format!("read {state:?}").to_lowercase(),
                None => "read gone".into(),
            };
            store.answer_machine_op(op.id, &answer, now)?;
        }
        let start = op.filter(|op| op.operation == "start");
        let run = store.open_machine_run(self.row.id)?;
        match state {
            Some(State::Starting | State::Up) => {
                if run.is_none() {
                    let from = start.as_ref().map_or(now, |op| op.sent_at);
                    store.begin_machine_run(self.row.id, from, self.row.hourly_price)?;
                }
                if start.is_some() {
                    self.has_started()?;
                }
            }
            Some(State::Stopped) | None => {
                if let Some((run, _)) = run {
                    store.end_machine_run(run, now)?;
                    self.watch.cost_asked_at = None;
                }
                // It ran until its deadline, unseen.
                if start.is_some() && self.watch.deadline.is_some_and(|at| at <= now) {
                    self.has_started()?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Keep the times `judge` counts from.
    fn note_up(&mut self, state: Result<State, &Failure>) {
        let now = self.pass.now;
        let Ok(state) = state else { return };
        if self.wanted_up()
            && let Some(sent) = self.watch.stop_sent_at
            && self.watch.recovery == 0
        {
            // The stop that was under way when yard wanted it up again.
            if state != State::Stopped && now - sent < TEN_MINUTES {
                return;
            }
            self.watch.stop_sent_at = None;
        }
        if matches!(state, State::Starting | State::Up) {
            self.watch.stopped_at = None;
            self.watch.started = true;
        }
        if state == State::Up || (!self.wanted_up() && state == State::Starting) {
            self.watch.up_since.get_or_insert(now);
        }
    }

    /// When the host's worker went away, or yardd's start when it has not
    /// been there since.
    fn worker_down_since(&self) -> i64 {
        let workers = &self.pass.shared.workers;
        let since = workers.down_since(&self.row.host);
        since.unwrap_or_else(|| workers.started())
    }

    /// Down from `since`: alert once that is `host_alert_secs` ago.
    fn down(&mut self, since: i64) -> Result<(), PassError> {
        self.watch.down_since = Some(since);
        match hosts::alerting(self.pass.config, Some(since), self.pass.now) {
            true => self.alert_down(since),
            false => Ok(()),
        }
    }

    fn alert_down(&self, since: i64) -> Result<(), PassError> {
        let Pass { store, config, .. } = self.pass;
        let host = &self.row.host;
        let waiting = hosts::held_up_by(store, host)?.len();
        let forgetter = store.set_up_role(config.alerts.host.first(), None);
        let card = host_card(
            host,
            false,
            Timestamp(since),
            Timestamp(self.pass.now),
            waiting,
            forgetter.as_deref(),
            &Labels::marks(),
        );
        Ok(self.pass.raise(hosts::down_key(host), card)?)
    }

    /// The worker is there: what was told about the machine is over.
    fn recovered(&self) -> Result<(), PassError> {
        let host = &self.row.host;
        let back = host_back(host, false);
        self.pass.store.end_alerts(&hosts::down_key(host), &back)?;
        let told = ["start", "unasked", "disk", "stop", "service"];
        Ok(self.pass.end_told(host, &told, &back)?)
    }

    /// The price of an hour now, when it is within the yes.
    fn priced(&self, machine: Option<&Machine>) -> Result<f64, Unpriced> {
        let price = match self.rental.price(&self.row.size) {
            Ok(Some(price)) if price.is_finite() && price >= 0.0 => price,
            _ => return Err(Unpriced::Unread),
        };
        let sizes = self.rental.facts().sizes;
        let known = sizes.iter().find(|(name, _)| *name == self.row.size);
        let billed = machine.and_then(|machine| machine.billing_multiplier);
        let price = match (known.and_then(|(_, times)| *times), billed) {
            (Some(known), Some(billed)) if billed > known && known > 0.0 => price * billed / known,
            _ => price,
        };
        match price > self.row.hourly_price + 1e-9 {
            true => Err(Unpriced::Higher(price)),
            false => Ok(price),
        }
    }

    /// Whether the owner has a question open on renting it for at least `price`.
    fn price_asked(&self, price: f64) -> Result<bool, PassError> {
        let store = self.pass.store;
        let Some(open) = store.open_machine_ask(KeepItem::Spend, &self.row.host)? else {
            return Ok(false);
        };
        let ask = RentAsk::from_body(&store.post(open)?.body);
        Ok(ask.is_some_and(|ask| ask.hourly_price >= price - 1e-9))
    }

    /// Say that the price is above the yes, and ask for a new one.
    fn ask_price(&mut self, price: f64) -> Result<(), PassError> {
        if self.watch.asked_price.is_some_and(|asked| price <= asked) {
            return Ok(());
        }
        let host = shown_host(&self.row.host);
        if self.pass.rented_in_config(&self.row.host)
            && !self.price_asked(price)?
            && let Err(error) = self.pass.asks().rent(&self.row.host, Some(price))
        {
            eprintln!("yardd: asking for a new yes for {host}: {error}");
        }
        // With no such question, it is asked again at a later look.
        let asked = self.price_asked(price)?;
        self.tell(
            "price",
            format!(
                "{host}'s machine now costs {} an hour, more than your yes of {}",
                dollars(price),
                dollars(self.row.hourly_price)
            ),
            "Yard does not run it at that price.",
            match asked {
                true => "Answer the question on renting it, or delete it.",
                false => "Yard could not ask for a new yes, and tries again. Or delete it.",
            },
        )?;
        if asked {
            self.watch.asked_price = Some(price);
        }
        Ok(())
    }

    /// The furthest deadline that still ends after the jobs' lease, but none
    /// past `ends`, when the money does, and whether the service allows as much
    /// as the lease needs.
    fn deadline(&self, ends: i64) -> (i64, bool) {
        let lease = self.pass.config.service.worker_lease_secs as i64 * 1000;
        let ahead = lease + TEN_MINUTES;
        let most = self.rental.facts().max_deadline_seconds;
        let most = most.map_or(i64::MAX, |secs| (secs as i64).saturating_mul(1000));
        ((self.pass.now + ahead.min(most)).min(ends), ahead <= most)
    }

    fn waiting(&self) -> bool {
        self.watch.retry_at.is_some_and(|at| self.pass.now < at)
    }

    /// Start the machine at a price already read.
    fn start(&mut self, price: f64) -> Result<Start, PassError> {
        if self.waiting() {
            return Ok(Start::Later);
        }
        if !self.affords_start(self.row.why == KEEP_DISK)? {
            self.want(ASLEEP, spend::LIMIT_REACHED.into())?;
            self.tell_limit()?;
            return Ok(Start::Later);
        }
        let ends = self.money()?.after_start().lasts_until();
        let (deadline, allowed) = self.deadline(ends);
        let host = shown_host(&self.row.host);
        if !allowed {
            self.tell(
                "start",
                format!("{host} can't start: {} stops machines too soon", self.row.service),
                "Its longest deadline would stop the machine before a cut-off job has ended.",
                "Set `worker_lease_secs` at least ten minutes below the service's longest deadline.",
            )?;
            return Ok(Start::Later);
        }
        // A configured toolchain may have changed while this machine slept.
        // Reserve the host before starting it, so even a fast worker cannot
        // take work while setup checks and, if necessary, reruns the script.
        let has_toolchain = self
            .pass
            .config
            .hosts
            .get(&self.row.host)
            .and_then(|host| host.rented.as_ref())
            .is_some_and(|rented| rented.toolchain.is_some());
        if self.row.setup_step.is_none()
            && self.row.why != KEEP_DISK
            && self.pass.setup.is_some()
            && has_toolchain
        {
            if !hosts::jobs_there(self.pass.store, &self.row.host)?.is_empty() {
                return Ok(Start::Later);
            }
            self.put_row(|row| row.setup_step = Some(WAKE_CHECK.into()))?;
            self.pass.shared.rest(&self.row.host, true);
        }
        // Saved before the call: if the answer is lost, this one may be in
        // force.
        let before = (self.watch.deadline, self.watch.deadline_moved_at);
        self.watch.deadline = Some(deadline);
        self.watch.deadline_moved_at = Some(self.pass.now);
        self.save()?;
        let secs = (deadline / 1000) as u64;
        let (store, now) = (self.pass.store, self.pass.now);
        // The run counts from the send, so a lost answer counts too.
        let price = price.max(self.row.hourly_price);
        let (op, run) = store.joined(|| {
            let op = self.begin("start")?;
            let run = match store.open_machine_run(self.row.id)? {
                Some(_) => None,
                None => Some(store.begin_machine_run(self.row.id, now, price)?),
            };
            Ok::<_, PassError>((op, run))
        })?;
        let answer = self.rental.start(&self.id, secs);
        store.joined(|| {
            self.answered(op, &state_of(&answer))?;
            // Only a refused call counts nothing.
            if let (Err(Failure::Refused(_)), Some(run)) = (&answer, run) {
                store.end_machine_run(run, now)?;
            }
            if answer.is_ok() {
                self.watch.up_since = None;
                self.watch.stopped_at = None;
                self.watch.retry_at = None;
                self.has_started()?;
            }
            Ok::<_, PassError>(())
        })?;
        match answer {
            Ok(_) => Ok(Start::Sent),
            Err(Failure::NoAnswer) => Ok(Start::Later),
            Err(failure) => {
                (self.watch.deadline, self.watch.deadline_moved_at) = before;
                Ok(match failure {
                    Failure::Refused(why) => Start::Refused(why),
                    _ => Start::Later,
                })
            }
        }
    }

    /// Wanted up and never started: start it when the price allows.
    fn first_start(&mut self, machine: Option<&Machine>) -> Result<(), PassError> {
        let keep_disk = self.row.why == KEEP_DISK;
        if !keep_disk {
            let host = &self.row.host;
            let asked = self.pass.store.open_machine_ask(KeepItem::Deletion, host)?;
            if self.watch.held || asked.is_some() {
                return Ok(());
            }
        }
        let recovering = self.watch.recovery == 1;
        let host = shown_host(&self.row.host);
        let price = match self.read_price(machine) {
            Ok(price) => price,
            Err(Unpriced::Higher(price)) => {
                self.ask_price(price)?;
                return self.want(ASLEEP, PRICE_UP.into());
            }
            Err(Unpriced::Unread) if recovering => return self.stays_failed(),
            Err(Unpriced::Unread) => {
                return self.tell(
                    "start",
                    format!("{host} waits: {} states no price", self.row.service),
                    "Yard starts no machine without reading its price first.",
                    "Nothing is needed: yard tries again.",
                );
            }
        };
        match self.start(price)? {
            Start::Sent => {
                let text = format!("{host} was started.");
                Ok(self
                    .pass
                    .end_told(&self.row.host, &["start", "price", "disk"], &text)?)
            }
            Start::Later => Ok(()),
            Start::Refused(why) => {
                if self.row.setup_step.as_deref() == Some(WAKE_CHECK) {
                    self.put_row(|row| row.setup_step = None)?;
                }
                self.tell(
                    "start",
                    format!("{} refused to start {host}: {why}", self.row.service),
                    "Its tickets wait. Yard does not ask again by itself.",
                    match self.row.setup_step {
                        Some(_) => {
                            "Look at the machine at the service, then run `yard host rent` on \
                             it to go on with its setup."
                        }
                        None => {
                            "Look at the machine at the service, then run `yard host sleep` on \
                             it: yard asks again when a ticket needs it."
                        }
                    },
                )?;
                self.want(ASLEEP, idle::refused_start(&self.row.service, &why))
            }
        }
    }

    /// Move the deadline when it is due and the price allows it. `Ok(true)`
    /// when none is due or it moved.
    fn move_deadline(&mut self, machine: Option<&Machine>) -> Result<bool, PassError> {
        let now = self.pass.now;
        let ends = self.money()?.lasts_until();
        // Less money is left than the deadline counted on.
        // In the whole seconds the service was sent, so that rounding moves
        // none.
        let short = self
            .watch
            .deadline
            .is_some_and(|at| ends / 1000 < at / 1000);
        let moved_at = self.watch.deadline_moved_at;
        let due = short || moved_at.is_none_or(|at| now - at >= TEN_MINUTES);
        if !due {
            return Ok(true);
        }
        let Some(machine) = machine else {
            return Ok(false);
        };
        if self.waiting() {
            return Ok(false);
        }
        let price = match self.read_price(Some(machine)) {
            Ok(price) => price.max(self.row.hourly_price),
            Err(Unpriced::Unread) => {
                // A deadline past the money comes forward without a price.
                // It is no later one, so the time of the last stays.
                let (deadline, _) = self.deadline(ends);
                if short && deadline > now {
                    self.send_deadline(deadline)?;
                }
                return Ok(false);
            }
            Err(Unpriced::Higher(price)) => {
                self.paid_since(price, moved_at)?;
                self.ask_price(price)?;
                self.want(ASLEEP, PRICE_UP.into())?;
                // A machine being set up runs no job: setup's steps stop it.
                if self.row.setup_step.is_none() {
                    self.go_to_sleep(Some(machine))?;
                }
                return Ok(false);
            }
        };
        let store = self.pass.store;
        if let Some((run, paid)) = store.open_machine_run(self.row.id)?
            && paid != price
        {
            store.change_machine_run_price(self.row.id, run, now, price)?;
        }
        let (deadline, _) = self.deadline(ends);
        // The money is gone: the deadline it has stops it.
        if deadline <= now {
            return Ok(false);
        }
        let moved = self.send_deadline(deadline)?;
        if moved {
            self.watch.deadline_moved_at = Some(now);
        }
        Ok(moved)
    }

    /// Give the service `deadline`, and say whether it took it.
    fn send_deadline(&mut self, deadline: i64) -> Result<bool, PassError> {
        let secs = (deadline / 1000) as u64;
        // A machine has one open operation. A step under way, such as a long
        // build, keeps it: a repeated deadline does no harm, so its intent
        // needs no record.
        let answer = match self.open_step()? {
            Some(_) => {
                let answer = self.rental.set_deadline(&self.id, secs);
                if let Err(Failure::Busy(wait)) = &answer {
                    self.watch.retry_at = Some(self.pass.now + setting_up::busy_for(*wait));
                }
                answer
            }
            None => self.send("set_deadline", |rental, id| rental.set_deadline(id, secs))?,
        };
        if answer.is_ok() {
            self.watch.deadline = Some(deadline);
        }
        Ok(answer.is_ok())
    }

    /// Count the open run at a price above the yes from when a price was last
    /// read: it may have gone up at any time since.
    fn paid_since(&self, price: f64, read: Option<i64>) -> Result<(), PassError> {
        let Pass { store, now, .. } = *self.pass;
        let Some((run, paid)) = store.open_machine_run(self.row.id)? else {
            return Ok(());
        };
        if price <= paid {
            return Ok(());
        }
        let runs = store.machine_runs_between(self.row.id, 0, now)?;
        let began = runs.last().map_or(now, |run| run.started_at);
        let from = read.unwrap_or(began).clamp(began, now);
        store.change_machine_run_price(self.row.id, run, from, price)?;
        Ok(())
    }

    /// Keep an up machine's deadline ahead of it, within its money. When that can't be done, stop
    /// its jobs and then the machine ten minutes before the deadline would.
    fn keep_up(&mut self, machine: Option<&Machine>) -> Result<(), PassError> {
        let not_told_to_sleep = self.wanted_up() || self.row.why == SLEEP_WHEN_DONE;
        let ends = self.money()?.lasts_until();
        if not_told_to_sleep && self.stop_at_limit(machine, ends)? {
            return Ok(());
        }
        let moved = self.move_deadline(machine)?;
        let near = |at: i64| self.pass.now >= at - TEN_MINUTES;
        let not_told_to_sleep = self.wanted_up() || self.row.why == SLEEP_WHEN_DONE;
        if !moved && not_told_to_sleep && self.watch.deadline.is_some_and(near) {
            let why = format!("{} gave no price in time", self.row.service);
            self.want(ASLEEP, why)?;
            match machine {
                Some(_) => self.go_to_sleep(machine)?,
                None => {
                    self.jobs_stopped()?;
                }
            }
        }
        Ok(())
    }

    /// Whether no job is left on the machine: those there are stopped through
    /// the worker, or ended as lost when it is away. After ten minutes of
    /// trying the machine is stopped all the same.
    fn jobs_stopped(&mut self) -> Result<bool, PassError> {
        let Pass { store, now, .. } = *self.pass;
        let host = &self.row.host;
        let jobs = hosts::jobs_there(store, host)?;
        if jobs.is_empty() {
            return Ok(true);
        }
        let since = *self.watch.draining_since.get_or_insert(now);
        if !self.pass.connected(host) || now - since >= TEN_MINUTES {
            let why = format!("{host}'s machine sleeps: {}", self.row.why);
            hosts::end_jobs_there(store, self.pass.shared, host, &why)?;
            return Ok(true);
        }
        let mut by_ticket = std::collections::BTreeMap::<TicketId, Vec<String>>::new();
        for job in jobs {
            by_ticket.entry(job.ticket).or_default().push(job.key);
        }
        for (ticket, keys) in by_ticket {
            if let Err(error) = (self.pass.stop_jobs)(ticket, &keys) {
                eprintln!("yardd: stopping {ticket}'s jobs on {host}: {error}");
            }
        }
        Ok(hosts::jobs_there(store, host)?.is_empty())
    }
}

#[cfg(test)]
#[path = "pass_tests.rs"]
mod tests;
