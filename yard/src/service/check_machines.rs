//! Whole checks sent to rented check machines when every build slot is taken
//! (`docs/design/machines.md`, "Check machines").
//!
//! [`Remote`] decides whether a check may go, reserves its worst cost, runs it
//! detached on a machine of its own and settles its bill. A run lives in its
//! ticket's `check_machine.*` events alone, so a new pass, or a restarted
//! `yardd`, goes on where the last one stopped and never starts it twice.
//! Only a pass counts. Every other end reads as a job lost with its host, and
//! the check runs whole on the lane's own host.
//!
//! Edit it for: which checks are sent, a run's steps on its machine, how it is
//! stopped, and what it is billed.

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::config::Config;
use crate::config::rentals::CheckMachines;
use crate::ports::PortError;
use crate::ports::git::Git;
use crate::ports::job_runner::live::CHECK_ENV;
use crate::ports::job_runner::slots::{SlotPaths, fill_check_env};
use crate::ports::job_runner::{JobHandle, JobKind, JobOutput, JobResult, JobSpec, JobState};
use crate::ports::rental::boat::Boat;
use crate::ports::rental::{CommandState, CommandStatus, Failure, Make, Rental, State};
use crate::store::{
    CheckMachineReservation, CheckMachineResult, CheckMachineRun, CheckMachineStart,
    CheckMachineUsage, NO_RESULT_LIMIT, NewPost, PostKind, Store, StoreError, YARDD,
};
use crate::types::TicketId;
use crate::values::git::wip_ref;

/// How far ahead a machine's deadline is ever set: with `yardd` gone, it stops
/// this soon.
const DEADLINE: u64 = 15 * 60;
/// How long a machine is kept for the next check after one ends.
const IDLE: u64 = 5 * 60;
/// The most that booting and setting a machine up may take.
const SETUP: u64 = 30 * 60;
/// How long nothing is sent after [`NO_RESULT_LIMIT`] no-results in a row.
const COOLDOWN_MS: i64 = 60 * 60 * 1000;
/// How often a run on a machine is asked about.
pub(crate) const POLL: Duration = Duration::from_secs(15);
const PREFIX: &str = "check-machine:";

const PREPARE: &str = include_str!("../../deploy/prepare-check.sh");
const DRIVER: &str = include_str!("../../deploy/run-check.sh");

/// Held while a command is started or a run is stopped, so a stop never
/// misses a command that is being started.
static GUARD: Mutex<()> = Mutex::new(());

/// The job key a handle on a check machine names; `None` for any other.
pub(crate) fn key_of(handle: &str) -> Option<&str> {
    handle.strip_prefix(PREFIX)
}

pub(crate) fn handle_of(key: &str) -> JobHandle {
    JobHandle(format!("{PREFIX}{key}"))
}

/// The rental `[check_machines]` names, whether or not sending is on: a run
/// under way finishes after it is turned off.
pub(crate) fn rental_of(config: &Config) -> Option<Boat> {
    let name = config.check_machines.rental.as_ref()?;
    config.rentals.get(name)?.key_file().map(Boat::new)
}

fn failed(what: impl std::fmt::Display) -> PortError {
    PortError::Failed {
        port: "check machine",
        message: what.to_string(),
    }
}

fn stored(error: StoreError) -> PortError {
    failed(error)
}

fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

fn label(number: u32) -> String {
    format!("yard-check-{number}")
}

fn seconds(store: &Store) -> u64 {
    u64::try_from(store.now().0 / 1000).unwrap_or(0)
}

/// Seconds since the run was reserved, which is when its bill begins.
fn elapsed(store: &Store, run: &CheckMachineRun) -> u64 {
    u64::try_from((store.now().0 - run.reserved_at.0) / 1000).unwrap_or(0)
}

/// What came of asking for a machine.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Offer {
    /// The check has a machine: its job's handle.
    Sent(JobHandle),
    /// Every machine has a check: ask again while the check waits.
    Busy,
    /// This check stays on its host.
    No,
}

/// A run's end, before its bill is written.
struct End {
    result: CheckMachineResult,
    why: String,
    /// Whether nothing of the run can still be going on its machine.
    clean: bool,
}

impl End {
    fn no_result(why: impl Into<String>, clean: bool) -> Self {
        End {
            result: CheckMachineResult::NoResult,
            why: why.into(),
            clean,
        }
    }
}

/// Where a step left a run.
enum Step {
    /// Nothing to do until the next poll.
    Later,
    /// The next step can be taken now.
    Again,
    Ended(End),
}

/// The check machines, as the pass of one repo uses them.
pub struct Remote<'a> {
    pub(crate) rental: &'a dyn Rental,
    pub(crate) settings: &'a CheckMachines,
    pub(crate) repo: &'a str,
    /// The repo's own check, and its environment with placeholders unfilled.
    pub(crate) check: &'a str,
    pub(crate) check_env: Vec<String>,
    /// The role told when machines keep giving no result.
    pub(crate) role: Option<&'a str>,
    pub(crate) git: &'a dyn Git,
    pub(crate) poll: Duration,
}

impl<'a> Remote<'a> {
    /// The check machines for `repo`, as `config` sets them; `None` for a repo
    /// it does not list.
    pub fn of(
        config: &'a Config,
        repo: &'a str,
        rental: &'a dyn Rental,
        git: &'a dyn Git,
    ) -> Option<Self> {
        let settings = config.repos.get(repo)?;
        Some(Remote {
            rental,
            settings: &config.check_machines,
            repo,
            check: &settings.check,
            check_env: config.repo_check_env(settings),
            role: config.repo_role(repo),
            git,
            poll: POLL,
        })
    }

    fn max_seconds(&self) -> u64 {
        SETUP + self.settings.timeout_mins * 60 + IDLE + DEADLINE
    }

    /// Whether `spec` is a check that may go to a machine, by what the store
    /// and settings say. Asks nothing of git or the rental.
    pub(crate) fn wants(&self, store: &Store, spec: &JobSpec) -> Result<bool, PortError> {
        let eligible = self.settings.enabled
            && self.settings.repos.iter().any(|repo| repo == self.repo)
            && self.settings.setup_script.is_some()
            && self.settings.monthly_limit_usd.is_some()
            && !self.check.trim().is_empty()
            && spec.kind == JobKind::Check
            && spec.command.is_none();
        let Some(head) = spec.head.as_ref().filter(|_| eligible) else {
            return Ok(false);
        };
        if store
            .check_machine_head_sent(spec.ticket, head)
            .map_err(stored)?
        {
            return Ok(false);
        }
        // A bare entry passes on the host's own value, which is never sent:
        // such a check stays on its host. `run-check.sh` sets the built-ins.
        let inherits = self
            .check_env
            .iter()
            .any(|entry| !entry.contains('=') && !CHECK_ENV.contains(&entry.as_str()));
        Ok(!inherits && !cooling(store)?)
    }

    /// Reserve a machine and the run's worst cost for the check `spec` under
    /// `key`, unless its head is not saved as it stands or money or hours are
    /// short. `ready` is asked last, just before the reservation: it fails
    /// when the job may no longer start.
    pub(crate) fn offer(
        &self,
        store: &Store,
        key: &str,
        spec: &JobSpec,
        ready: &dyn Fn() -> Result<(), PortError>,
    ) -> Result<Offer, PortError> {
        let mut free = Vec::new();
        for number in 1..=self.settings.machines {
            let label = label(number);
            if !store.check_machine_busy(&label).map_err(stored)? {
                free.push(label);
            }
        }
        if free.is_empty() {
            return Ok(Offer::Busy);
        }
        let (Some(head), Some(limit)) = (&spec.head, self.settings.monthly_limit_usd) else {
            return Ok(Offer::No);
        };
        let Some(worktree) = store
            .recorded_worktree(spec.ticket)
            .map_err(stored)?
            .filter(|worktree| worktree.path == spec.worktree)
        else {
            return Ok(Offer::No);
        };
        let stays = |why: &str| {
            eprintln!("yardd: {key} is not sent to a check machine: {why}");
            Ok(Offer::No)
        };
        match self.git.changed(&worktree) {
            Ok(false) => {}
            Ok(true) => return stays("its worktree has changes"),
            Err(error) => return stays(&error.to_string()),
        }
        match self.git.saved_head(&worktree) {
            Ok(Some(saved)) if saved == *head => {}
            Ok(_) => return stays("its head is not saved on the remote"),
            Err(error) => return stays(&error.to_string()),
        }
        // What the check reads as `origin/main` here, not where the head
        // left it.
        let base = match self.git.main_head(&worktree) {
            Ok(Some(base)) => base,
            Ok(None) => return stays("its lane has no main"),
            Err(error) => return stays(&error.to_string()),
        };
        if let Err(error) = self.setup_script() {
            return stays(&error);
        }
        let hourly_dollars = match self.rental.price(&self.settings.size) {
            Ok(Some(price)) if price.is_finite() && price > 0.0 => price,
            other => return stays(&format!("no price for its machine: {other:?}")),
        };
        let limits = self.rental.limits();
        ready()?;
        // Asked again here: a check may have waited since `wants`.
        if cooling(store)? {
            return Ok(Offer::No);
        }
        for machine in free {
            let run = CheckMachineReservation {
                key: key.to_string(),
                machine,
                head: head.clone(),
                base: base.clone(),
                max_seconds: self.max_seconds(),
                hourly_dollars,
            };
            if store
                .reserve_check_machine(spec.ticket, &run, limit.0, &limits)
                .map_err(stored)?
            {
                return Ok(Offer::Sent(handle_of(key)));
            }
        }
        // Others may have taken the free ones since they were listed.
        for number in 1..=self.settings.machines {
            if !store.check_machine_busy(&label(number)).map_err(stored)? {
                return stays("the month's limit or the rental's hours are short");
            }
        }
        Ok(Offer::Busy)
    }

    fn setup_script(&self) -> Result<String, String> {
        let path = self
            .settings
            .setup_script
            .as_ref()
            .ok_or("no setup script is set")?;
        std::fs::read_to_string(path).map_err(|error| format!("the setup script: {error}"))
    }

    /// Take the run under `key` on until it ends or `timeout` passes, when
    /// the answer is `None`. Whoever calls next goes on with the same run.
    pub(crate) fn drive(
        &self,
        store: &Store,
        key: &str,
        timeout: Duration,
    ) -> Result<Option<JobState>, PortError> {
        let begun = Instant::now();
        loop {
            let run = load(store, key)?;
            if let Some(usage) = &run.usage {
                return Ok(Some(match usage.result {
                    CheckMachineResult::Pass => JobState::Succeeded,
                    _ => JobState::Failed,
                }));
            }
            match self.step(store, &run)? {
                Step::Ended(end) => {
                    self.finish(store, &run, &end)?;
                    continue;
                }
                Step::Again => continue,
                Step::Later => {}
            }
            let left = timeout.saturating_sub(begun.elapsed());
            if left.is_zero() {
                return Ok(None);
            }
            std::thread::sleep(self.poll.min(left));
        }
    }

    fn step(&self, store: &Store, run: &CheckMachineRun) -> Result<Step, PortError> {
        let spent = elapsed(store, run);
        if spent >= run.reservation.max_seconds.saturating_sub(IDLE + DEADLINE) {
            return Ok(Step::Ended(End::no_result("it ran out of time", false)));
        }
        let Some(start) = &run.start else {
            if spent >= DEADLINE {
                let why = "its machine did not come up in 15 minutes";
                return Ok(Step::Ended(End::no_result(why, false)));
            }
            return self.prepare(store, run);
        };
        let Some(process) = start.process else {
            // A start under way holds the guard: with it free and still no
            // process, the start's answer was lost, and it is not repeated.
            let _guard = GUARD.lock().unwrap_or_else(|e| e.into_inner());
            let again = load(store, &run.reservation.key)?;
            if again.usage.is_some() || again.start.is_some_and(|s| s.process.is_some()) {
                return Ok(Step::Again);
            }
            let why = "whether its command started is not known";
            return Ok(Step::Ended(End::no_result(why, false)));
        };
        Ok(match self.rental.command(&start.machine_id, process) {
            Ok(status) => match status.state {
                CommandState::Running => {
                    let ahead = seconds(store) + DEADLINE;
                    if let Err(error) = self.rental.set_deadline(&start.machine_id, ahead) {
                        eprintln!(
                            "yardd: moving the deadline of {}: {error:?}",
                            run.reservation.machine
                        );
                    }
                    Step::Later
                }
                CommandState::Exited => Step::Ended(outcome(&status, &run.reservation.head.0)),
                CommandState::Lost => {
                    Step::Ended(End::no_result("the machine lost its command", false))
                }
                CommandState::Unknown => Step::Later,
            },
            Err(Failure::NoAnswer | Failure::Busy(_)) => Step::Later,
            Err(error) => {
                let why = format!("its command cannot be read: {error:?}");
                Step::Ended(End::no_result(why, false))
            }
        })
    }

    /// Bring the run's machine up and start its command there.
    fn prepare(&self, store: &Store, run: &CheckMachineRun) -> Result<Step, PortError> {
        let reservation = &run.reservation;
        let later = |error: Failure, what: &str| match error {
            Failure::NoAnswer | Failure::Busy(_) => Step::Later,
            error => Step::Ended(End::no_result(format!("{what}: {error:?}"), false)),
        };
        let ahead = seconds(store) + DEADLINE;
        let machine = match self.rental.find(&reservation.machine) {
            Ok(found) => match found.as_slice() {
                [] => {
                    let reserved = u64::try_from(run.reserved_at.0 / 1000).unwrap_or(0);
                    let made = self.rental.make(&Make {
                        name: reservation.machine.clone(),
                        label: reservation.machine.clone(),
                        size: self.settings.size.clone(),
                        key: reservation.key.clone(),
                        // Fixed by the reservation, so a repeated make asks
                        // for the same machine.
                        deadline: reserved + DEADLINE,
                    });
                    match made {
                        Ok(machine) => machine,
                        Err(error) => return Ok(later(error, "no machine was made")),
                    }
                }
                [one] => one.clone(),
                many => {
                    let why = format!("{} machines have its label", many.len());
                    return Ok(Step::Ended(End::no_result(why, false)));
                }
            },
            Err(error) => return Ok(later(error, "its machine cannot be found")),
        };
        match machine.state {
            State::Up => {}
            State::Stopped => {
                return Ok(match self.rental.start(&machine.id, ahead) {
                    Ok(_) => Step::Later,
                    Err(error) => later(error, "its machine did not start"),
                });
            }
            State::Failed => {
                return Ok(Step::Ended(End::no_result("its machine failed", false)));
            }
            State::Starting | State::Stopping | State::Deleting | State::Unknown => {
                return Ok(Step::Later);
            }
        }
        if let Err(error) = self.rental.set_deadline(&machine.id, ahead) {
            return Ok(later(error, "its machine's deadline did not move"));
        }
        let setup = match self.setup_script() {
            Ok(setup) => setup,
            Err(error) => return Ok(Step::Ended(End::no_result(error, true))),
        };
        for (name, text) in [
            ("setup.sh", setup.as_str()),
            ("prepare-check.sh", PREPARE),
            ("run-check.sh", DRIVER),
        ] {
            let write = format!(
                "set -e; d=/opt/yard-check; install -d -m 755 $d; cat > $d/{name}.new; \
                 chmod 755 $d/{name}.new; mv -f $d/{name}.new $d/{name}"
            );
            match self.rental.run(&machine.id, &write, "root", text, 60) {
                Ok(status) if status.exit_code == Some(0) => {}
                Ok(status) => {
                    let why = format!("writing {name} there failed: {}", status.stderr.trim());
                    return Ok(Step::Ended(End::no_result(why, true)));
                }
                Err(error) => return Ok(later(error, "its scripts were not written")),
            }
        }
        let command = match self.command(store, run) {
            Ok(command) => command,
            Err(error) => return Ok(Step::Ended(End::no_result(error.to_string(), true))),
        };
        let _guard = GUARD.lock().unwrap_or_else(|e| e.into_inner());
        let again = load(store, &reservation.key)?;
        if again.usage.is_some() || again.start.is_some() {
            return Ok(Step::Again);
        }
        let mut start = CheckMachineStart {
            key: reservation.key.clone(),
            machine_id: machine.id.clone(),
            process: None,
        };
        store.start_check_machine(&start).map_err(stored)?;
        match self.rental.start_command(&machine.id, &command, "root") {
            Ok(process) => {
                start.process = Some(process);
                store.start_check_machine(&start).map_err(stored)?;
                Ok(Step::Again)
            }
            // It may have started all the same: the machine is stopped.
            Err(error) => {
                let why = format!("its command did not start: {error:?}");
                Ok(Step::Ended(End::no_result(why, false)))
            }
        }
    }

    /// The command that runs the check: `run-check.sh` with the commits, the
    /// repo's check and its environment. No token or key is in it.
    fn command(&self, store: &Store, run: &CheckMachineRun) -> Result<String, PortError> {
        let worktree = store
            .recorded_worktree(run.ticket)
            .map_err(stored)?
            .ok_or_else(|| failed("its ticket has no worktree on record"))?;
        let home = PathBuf::from("/home/lane");
        let paths = SlotPaths {
            slot: 1,
            checkout: home.join("checkout"),
            cache: home.join("cache"),
            slot_dir: home.join("slot"),
        };
        let mut args = vec![
            "/opt/yard-check/run-check.sh".to_string(),
            format!("https://github.com/{}.git", self.repo),
            wip_ref(&worktree.branch),
            run.reservation.head.0.clone(),
            run.reservation.base.0.clone(),
            self.settings.need_free_gb.to_string(),
            (self.settings.timeout_mins * 60).to_string(),
            self.check.to_string(),
        ];
        let filled = fill_check_env(&self.check_env, Some(&paths));
        args.extend(filled.into_iter().filter(|entry| entry.contains('=')));
        // Kept between checks, where the slot's own directory is emptied.
        args.push("CARGO_TARGET_DIR=/home/lane/build".to_string());
        args.extend(self.settings.env.iter().cloned());
        let args: Vec<String> = args.iter().map(|arg| quoted(arg)).collect();
        Ok(args.join(" "))
    }

    /// Leave the machine for the next check, or stop it when something of the
    /// run may still be going there, then write the run's bill.
    fn finish(&self, store: &Store, run: &CheckMachineRun, end: &End) -> Result<(), PortError> {
        let machine = &run.reservation.machine;
        eprintln!(
            "yardd: {} on {machine}: {:?}: {}",
            run.reservation.key, end.result, end.why
        );
        let after = match machine_id(self.rental, run) {
            Ok(None) => 0,
            Ok(Some(id)) => release(self.rental, store, &id, end.clean),
            Err(_) => DEADLINE,
        };
        settle(store, run, after, end.result)?;
        if end.result == CheckMachineResult::NoResult {
            self.tell_role(store, machine, &end.why);
        }
        Ok(())
    }

    /// Tell the repo's role once, when the no-results reach the limit.
    fn tell_role(&self, store: &Store, machine: &str, why: &str) {
        let streak = store.check_machine_no_results();
        let reached = matches!(streak, Ok(Some(streak)) if streak.count == NO_RESULT_LIMIT);
        let Some(role) = self.role.filter(|_| reached) else {
            return;
        };
        let posted = store.new_post(&NewPost {
            sender: YARDD.to_string(),
            addressee: Some(role.to_string()),
            kind: PostKind::Alert,
            ticket: None,
            reply_to: None,
            body: format!(
                "The last {NO_RESULT_LIMIT} checks sent to check machines gave no result, so \
                 none is sent for an hour; checks run on their own hosts. The last, on \
                 {machine}: {why}."
            ),
        });
        if let Err(error) = posted {
            eprintln!("yardd: telling {role} about the check machines: {error}");
        }
    }
}

/// Whether nothing is sent for now, after no-results in a row.
fn cooling(store: &Store) -> Result<bool, PortError> {
    let streak = store.check_machine_no_results().map_err(stored)?;
    Ok(streak.is_some_and(|streak| {
        streak.count >= NO_RESULT_LIMIT && store.now().0 - streak.newest.0 < COOLDOWN_MS
    }))
}

fn load(store: &Store, key: &str) -> Result<CheckMachineRun, PortError> {
    store
        .check_machine_run(key)
        .map_err(stored)?
        .ok_or_else(|| failed(format!("{key} has no run on a check machine")))
}

/// What the ended command says of `head`. Only the driver's own last line and
/// exit code count, as `deploy/run-check.sh` states them.
fn outcome(status: &CommandStatus, head: &str) -> End {
    let last = status.stdout.lines().next_back().unwrap_or_default();
    let passed = format!("# yard-check passed {head}");
    if status.exit_code == Some(0) && last == passed {
        return End {
            result: CheckMachineResult::Pass,
            why: "the check passed".into(),
            clean: true,
        };
    }
    if let Some(code) = last.strip_prefix("# yard-check failed ") {
        return End {
            result: CheckMachineResult::Failed,
            why: format!("the check exited {code}; it runs again on its host"),
            clean: true,
        };
    }
    let said = status.stderr.lines().next_back().unwrap_or("no answer");
    End::no_result(format!("exit {:?}: {said}", status.exit_code), true)
}

/// The id of the run's machine, when it has one.
fn machine_id(rental: &dyn Rental, run: &CheckMachineRun) -> Result<Option<String>, Failure> {
    if let Some(start) = &run.start {
        return Ok(Some(start.machine_id.clone()));
    }
    let found = rental.find(&run.reservation.machine)?;
    Ok(match found.as_slice() {
        [one] if !matches!(one.state, State::Stopped | State::Deleting) => Some(one.id.clone()),
        _ => None,
    })
}

/// Stop a machine; one that is gone is stopped.
fn stop_machine(rental: &dyn Rental, id: &str) -> Result<(), Failure> {
    match rental.stop(id) {
        Ok(_) | Err(Failure::Gone) => Ok(()),
        Err(error) => Err(error),
    }
}

/// Let machine `id` go after a run and return the most seconds it is still
/// billed for: idle for the next check when `clean`, none when stopped now.
fn release(rental: &dyn Rental, store: &Store, id: &str, clean: bool) -> u64 {
    if clean && rental.set_deadline(id, seconds(store) + IDLE).is_ok() {
        return IDLE;
    }
    match stop_machine(rental, id) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("yardd: stopping check machine {id}: {error:?}; its deadline stops it");
            DEADLINE
        }
    }
}

/// Write the run's bill: its time so far and `after` seconds more, at the
/// rate it was reserved at, less the idle time an earlier run on its machine
/// already paid for. One already written stays.
fn settle(
    store: &Store,
    run: &CheckMachineRun,
    after: u64,
    result: CheckMachineResult,
) -> Result<(), PortError> {
    let reservation = &run.reservation;
    let paid_until = store
        .check_machine_idle_until(&reservation.machine)
        .map_err(stored)?;
    let paid = paid_until.map_or(0, |until| {
        u64::try_from((until.0 - run.reserved_at.0) / 1000).unwrap_or(0)
    });
    let seconds = (elapsed(store, run) + after)
        .saturating_sub(paid)
        .min(reservation.max_seconds);
    let settled = store.settle_check_machine(
        run.ticket,
        &CheckMachineUsage {
            key: reservation.key.clone(),
            machine: reservation.machine.clone(),
            seconds,
            paid_until_ms: store.now().0 + after as i64 * 1000,
            dollars: seconds as f64 * reservation.hourly_dollars / 3600.0,
            result,
            correction: false,
        },
    );
    match settled {
        Err(_) if load(store, &reservation.key)?.usage.is_some() => Ok(()),
        settled => settled.map_err(stored),
    }
}

/// End the run a job key, or its handle, has on a check machine; nothing to
/// do when it has none or it ended. With no `rental` to ask, its machine is
/// left to its deadline and billed to the end. An error means the command may
/// still be running, and the caller tries again.
pub(crate) fn stop(rental: Option<&dyn Rental>, store: &Store, key: &str) -> Result<(), PortError> {
    let key = key_of(key).unwrap_or(key);
    let open = || -> Result<Option<CheckMachineRun>, PortError> {
        let run = store.check_machine_run(key).map_err(stored)?;
        Ok(run.filter(|run| run.usage.is_none()))
    };
    if open()?.is_none() {
        return Ok(());
    }
    let _guard = GUARD.lock().unwrap_or_else(|e| e.into_inner());
    let Some(run) = open()? else {
        return Ok(());
    };
    let Some(rental) = rental else {
        let most = run.reservation.max_seconds;
        return settle(store, &run, most, CheckMachineResult::Stopped);
    };
    let after = match &run.start {
        None => match machine_id(rental, &run) {
            Ok(None) => 0,
            Ok(Some(id)) => release(rental, store, &id, true),
            Err(_) => DEADLINE,
        },
        Some(start) => {
            let id = &start.machine_id;
            let ended = start.process.is_some_and(|process| {
                let stopped = matches!(
                    rental.stop_command(id, process),
                    Ok(()) | Err(Failure::Gone)
                );
                // Exit 1 is pkill's "no such process".
                let killed = rental.run(id, "pkill -KILL -u lane", "root", "", 60);
                stopped
                    && match killed {
                        Ok(status) => matches!(status.exit_code, Some(0 | 1)),
                        Err(error) => error == Failure::Gone,
                    }
            });
            if ended {
                release(rental, store, id, true)
            } else {
                stop_machine(rental, id).map_err(|error| {
                    failed(format!("stopping {}: {error:?}", run.reservation.machine))
                })?;
                0
            }
        }
    };
    settle(store, &run, after, CheckMachineResult::Stopped)
}

/// What a settled run gives the conductor. A pass is a check's own pass; the
/// log names the machine and the cost.
pub(crate) fn result(store: &Store, handle: &JobHandle) -> Result<JobResult, PortError> {
    let key = key_of(&handle.0).unwrap_or(&handle.0);
    let run = load(store, key)?;
    let usage = run
        .usage
        .ok_or_else(|| failed(format!("{key} has not ended")))?;
    let (did, exit) = match usage.result {
        CheckMachineResult::Pass => ("passed", "0"),
        CheckMachineResult::Failed => ("failed", "1"),
        CheckMachineResult::NoResult => ("gave no result", "75"),
        CheckMachineResult::Stopped => ("was stopped", "143"),
    };
    Ok(JobResult {
        log: format!(
            "the check {did} on check machine {} ({} s, ${:.2})",
            usage.machine, usage.seconds, usage.dollars
        ),
        tokens: None,
        usage: Default::default(),
        output: JobOutput::Check {
            failed: vec![],
            failed_on_base: vec![],
            exit: exit.to_string(),
            flaky: vec![],
            running: vec![],
            base_timed_out: false,
            token_lost: false,
            test_report: None,
        },
        errors: None,
        cut: false,
    })
}

/// Whether the run behind `handle` ended with anything but a pass: the job is
/// lost, not failed, and its check runs whole on its own host.
pub(crate) fn lost(store: &Store, handle: &JobHandle) -> bool {
    key_of(&handle.0).is_some_and(|key| {
        let run = store.check_machine_run(key).ok().flatten();
        run.and_then(|run| run.usage)
            .is_some_and(|usage| usage.result != CheckMachineResult::Pass)
    })
}

/// Settle a run no rental is configured for any more, so its check falls back
/// to its host.
pub(crate) fn abandon(store: &Store, key: &str) -> Result<JobState, PortError> {
    let run = load(store, key)?;
    match run.usage {
        Some(usage) if usage.result == CheckMachineResult::Pass => Ok(JobState::Succeeded),
        Some(_) => Ok(JobState::Failed),
        None => {
            let most = run.reservation.max_seconds;
            settle(store, &run, most, CheckMachineResult::NoResult)?;
            Ok(JobState::Failed)
        }
    }
}

/// The lines `yard ticket show` adds for the runs of `ticket`'s events: where
/// each check ran and what it cost.
pub(crate) fn lines<'a>(
    events: impl Iterator<Item = (&'a str, &'a serde_json::Value)>,
) -> Vec<String> {
    let mut lines: Vec<(String, String)> = Vec::new();
    for (name, payload) in events {
        let key = payload["key"].as_str().unwrap_or_default();
        let machine = payload["machine"].as_str().unwrap_or("?");
        let head = payload["head"].as_str().unwrap_or_default();
        match name {
            crate::store::CHECK_MACHINE_RESERVED => {
                let short = head.get(..9).unwrap_or(head);
                lines.push((
                    key.to_string(),
                    format!("check of {short} on {machine}: running"),
                ));
            }
            crate::store::CHECK_MACHINE_USAGE => {
                let said = match payload["result"].as_str().unwrap_or("?") {
                    "no_result" => "no result",
                    other => other,
                };
                if let Some((_, line)) = lines.iter_mut().find(|(at, _)| at == key) {
                    // A later bill for the run replaces what an earlier said.
                    let begun = line.rsplit_once(": ").map_or("", |(begun, _)| begun);
                    *line = format!(
                        "{begun}: {said}, {} s, ${:.2}",
                        payload["seconds"].as_u64().unwrap_or(0),
                        payload["dollars"].as_f64().unwrap_or(0.0)
                    );
                }
            }
            _ => {}
        }
    }
    lines.into_iter().map(|(_, line)| line).collect()
}

/// End every unfinished check of `ticket` that runs on a check machine and
/// that `wanted` names, as its stop asks. `ended` gets each job that ended and
/// `failed_to` each that did not, with why.
pub(crate) fn stop_ticket(
    rental: Option<&dyn Rental>,
    store: &Store,
    ticket: TicketId,
    wanted: &dyn Fn(&str) -> bool,
    ended: &mut dyn FnMut(&str) -> Result<(), StoreError>,
    failed_to: &mut dyn FnMut(&str, &str),
) -> Result<(), StoreError> {
    for job in store.unfinished_jobs(ticket)? {
        if !wanted(&job.key) || store.check_machine_run(&job.key)?.is_none() {
            continue;
        }
        match stop(rental, store, &job.key) {
            Ok(()) => ended(&job.key)?,
            Err(error) => failed_to(&job.key, &error.to_string()),
        }
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests;
