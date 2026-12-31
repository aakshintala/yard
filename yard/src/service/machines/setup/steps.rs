//! Resumable preparation of a rented lane host (machines.md, "First-time
//! setup"): each step is a check and an action, recorded when it passes.
//!
//! Edit it for: the steps, what each sends to the machine, how a failure is
//! counted and when it stops the machine. The scripts are in `deploy/rented/`
//! and hold no secret. The caller serializes operations per machine, as in
//! `create`. Nothing calls this yet: renting remains switched off.
//!
//! Every attempt at an action is a `machine_ops` row, `setup:<step>`, so its
//! failures are counted across a restart. The count starts again after a stop.

use super::{SetupError, millis, random_key, stop};
use crate::ports::redact::Redactor;
use crate::ports::rental::{CommandState, Failure, Input, Rental, State};
use crate::store::machine_asks::{ASLEEP, UP};
use crate::store::machines::RentedMachine;
use crate::store::{Store, StoreError};

const USERS: &str = include_str!("../../../../deploy/rented/users.sh");
const BINARY: &str = include_str!("../../../../deploy/rented/binary.sh");
const UNPACK: &str = include_str!("../../../../deploy/rented/unpack.py");
const PUT_SECRET: &str = include_str!("../../../../deploy/rented/put-secret.sh");
/// The update helper and its installer, built into `yardd`, so they are always
/// the ones of its own commit.
const HELPER: [(&str, &str); 6] = [
    (
        "install-update-helper.sh",
        include_str!("../../../../deploy/install-update-helper.sh"),
    ),
    (
        "yard-update.py",
        include_str!("../../../../deploy/yard-update.py"),
    ),
    (
        "systemd/yard-update-gate.conf",
        include_str!("../../../../deploy/systemd/yard-update-gate.conf"),
    ),
    (
        "systemd/yard-update-boot.service",
        include_str!("../../../../deploy/systemd/yard-update-boot.service"),
    ),
    (
        "systemd/yard-update.service",
        include_str!("../../../../deploy/systemd/yard-update.service"),
    ),
    (
        "systemd/yard-update.path",
        include_str!("../../../../deploy/systemd/yard-update.path"),
    ),
];
/// On the machine, in memory, so never in the service's copy of the disk.
const FOLDER: &str = "/run/yard-setup";
const TOKEN_FILE: &str = "/run/yard-setup/github-token";

/// An action's exit code for "its unit is still running": run it again later.
const STILL_RUNNING: i64 = 75;
/// A step that fails this often stops the machine.
const TRIES: usize = 3;
const CHECK_SECS: u64 = 60;
const ACTION_SECS: u64 = 600;
/// The most of an error line that is kept.
const LINE_CHARS: usize = 300;

/// The steps built so far, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Users,
    Binary,
}

const STEPS: [Step; 2] = [Step::Users, Step::Binary];

impl Step {
    pub fn name(self) -> &'static str {
        match self {
            Step::Users => "users",
            Step::Binary => "binary",
        }
    }
}

/// What the steps put on the machine.
pub struct Inputs<'a> {
    /// The address the host's commits carry.
    pub email: &'a str,
    /// The `owner/name` builds come from.
    pub repo: &'a str,
    /// All 40 digits of the commit `yardd` was built from.
    pub commit: &'a str,
    /// Mints a short-lived read-only GitHub token. Asked only when it is needed.
    pub token: &'a dyn Fn() -> Result<String, Failure>,
}

/// Where preparation stands. Nothing here holds a secret.
#[derive(Debug, PartialEq)]
pub enum Outcome {
    /// Every step built so far has passed.
    Prepared,
    /// The machine is not up, so no step ran.
    NotUp(State),
    /// A step's action still runs on the machine: call again later.
    Running(Step),
    /// A step failed, and may be tried again.
    Failed { step: Step, line: String },
    /// Yard wants the machine asleep. `why` is what the person is told: the
    /// step and its last error line. Call again until `stopped`.
    Stopped { why: String, stopped: bool },
}

/// One command's end: its exit code and last line, with secrets removed.
struct Ended {
    code: i64,
    line: String,
}

struct Host<'a> {
    rental: &'a dyn Rental,
    id: &'a str,
    redactor: &'a Redactor<'a>,
}

fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

fn command(program: &str, script: &str, arguments: &[&str]) -> String {
    let mut words = vec![program.to_string(), quoted(script)];
    words.extend(arguments.iter().map(|word| quoted(word)));
    words.join(" ")
}

fn shell(script: &str, arguments: &[&str]) -> String {
    command("/bin/sh -c", script, &[&["yard-setup"], arguments].concat())
}

impl Host<'_> {
    /// Run one command as root. `secret` is what its output must not show.
    fn run(
        &self,
        command: &str,
        input: Input<'_>,
        secs: u64,
        secret: Option<&str>,
    ) -> Result<Ended, Failure> {
        let status = self.rental.run(self.id, command, "root", input, secs)?;
        // Without an exit code the command may have done anything: check again.
        let (CommandState::Exited, Some(code)) = (status.state, status.exit_code) else {
            return Err(Failure::NoAnswer);
        };
        let output = format!("{}\n{}", status.stdout, status.stderr);
        Ok(Ended {
            code,
            line: self.last_line(&output, secret),
        })
    }

    fn last_line(&self, output: &str, secret: Option<&str>) -> String {
        let held: Vec<String> = secret.into_iter().map(String::from).collect();
        match self.redactor.redact_with(output, &held) {
            Ok(clean) => {
                let last = clean.lines().rev().find(|line| !line.trim().is_empty());
                last.unwrap_or("it said nothing")
                    .trim()
                    .chars()
                    .take(LINE_CHARS)
                    .collect()
            }
            Err(_) => "its output could not be cleaned, so it is not shown".into(),
        }
    }

    fn check(&self, step: Step, inputs: &Inputs<'_>) -> Result<Ended, Failure> {
        let command = match step {
            Step::Users => shell(USERS, &["check", inputs.email]),
            Step::Binary => shell(BINARY, &["check", inputs.commit]),
        };
        self.run(&command, Input::new(""), CHECK_SECS, None)
    }

    fn act(&self, step: Step, inputs: &Inputs<'_>) -> Result<Ended, Failure> {
        if step == Step::Users {
            let command = shell(USERS, &["act", inputs.email]);
            return self.run(&command, Input::new(""), ACTION_SECS, None);
        }
        let texts = serde_json::json!(HELPER.map(|(_, text)| text)).to_string();
        let names = HELPER.map(|(name, _)| name);
        let unpack = command(
            "/usr/bin/python3 -I -c",
            UNPACK,
            &[&[FOLDER], &names[..]].concat(),
        );
        let sent = self.run(&unpack, Input::new(&texts), CHECK_SECS, None)?;
        if sent.code != 0 {
            return Ok(sent);
        }
        let token = (inputs.token)()?;
        let put = shell(PUT_SECRET, &[TOKEN_FILE]);
        let sent = self.run(&put, Input::new(&token), CHECK_SECS, Some(&token))?;
        if sent.code != 0 {
            return Ok(sent);
        }
        let act = shell(BINARY, &["act", inputs.commit, inputs.repo, TOKEN_FILE]);
        self.run(&act, Input::new(""), ACTION_SECS, Some(&token))
    }
}

/// Take the machine through every step it has not passed, stopping at the
/// first failure. Call it again to try again or after a lost answer: a step
/// already done costs one check, and a recorded one nothing.
pub fn prepare(
    store: &Store,
    rental: &dyn Rental,
    id: i64,
    now: u64,
    inputs: &Inputs<'_>,
    redactor: &Redactor<'_>,
) -> Result<Outcome, SetupError> {
    let mut row = store
        .rented_machine(id)?
        .ok_or(SetupError::MissingMachine)?;
    let Some(machine) = row.service_id.clone().filter(|_| !row.gone) else {
        return Err(SetupError::InvalidIntent);
    };
    let ops = store.machine_ops(id)?;
    let mut open = ops
        .iter()
        .find(|op| op.answer.is_none())
        .map(|op| (op.id, op.operation.clone()));
    if row.wanted != UP {
        // Including after a restart between the third failure and its stop.
        if let Some((op, _)) = open.filter(|(_, name)| name.starts_with("setup:")) {
            store.answer_machine_op(op, "dropped", millis(now))?;
        }
        return stopped(store, rental, &row, now);
    }
    if open
        .as_ref()
        .is_some_and(|(_, name)| !name.starts_with("setup:"))
    {
        return Err(SetupError::InvalidIntent);
    }
    let state = rental.read(&machine)?.state;
    if state != State::Up {
        return Ok(Outcome::NotUp(state));
    }
    let host = Host {
        rental,
        id: &machine,
        redactor,
    };
    let first = match row.setup_step.as_deref() {
        None => 0,
        // A step after the ones here has passed, so these have too.
        Some(passed) => STEPS
            .iter()
            .position(|step| step.name() == passed)
            .map_or(STEPS.len(), |at| at + 1),
    };
    for &step in &STEPS[first..] {
        let name = format!("setup:{}", step.name());
        let before = match host.check(step, inputs) {
            Err(Failure::Refused(words)) => {
                let line = host.last_line(&words, None);
                let op = open.take().map(|(op, _)| (op, "refused".into()));
                return halt(store, rental, row, now, step, &line, op);
            }
            before => before?,
        };
        if before.code != 0 {
            let op = match open.take().filter(|(_, open)| *open == name) {
                Some((op, _)) => op,
                None => store.begin_machine_op(id, &name, &random_key()?, millis(now))?,
            };
            open = Some((op, name.clone()));
            // An open row stays open on a lost answer or `Busy`: the next call
            // checks before it does anything again.
            let (acted, refused) = match host.act(step, inputs) {
                Ok(acted) => (acted, false),
                Err(Failure::Refused(words)) => (
                    Ended {
                        code: 1,
                        line: host.last_line(&words, None),
                    },
                    true,
                ),
                Err(failure) => return Err(failure.into()),
            };
            if acted.code == STILL_RUNNING {
                return Ok(Outcome::Running(step));
            }
            let failed = match refused {
                true => Some(acted),
                false => match host.check(step, inputs) {
                    Ok(again) if again.code == 0 => None,
                    Ok(again) if acted.code == 0 => Some(again),
                    Ok(_) => Some(acted),
                    Err(Failure::Refused(words)) => {
                        let line = host.last_line(&words, None);
                        let op = Some((op, "refused".into()));
                        return halt(store, rental, row, now, step, &line, op);
                    }
                    Err(failure) => return Err(failure.into()),
                },
            };
            if let Some(Ended { code, line }) = failed {
                let failures = ops
                    .iter()
                    .rev()
                    .take_while(|op| op.operation != "stop")
                    .filter(|op| {
                        op.operation == name
                            && op
                                .answer
                                .as_deref()
                                .is_some_and(|a| a.starts_with("failed"))
                    })
                    .count()
                    + 1;
                // The service's own no is not repeated.
                let answer = format!("failed, exit {code}");
                if refused || failures >= TRIES {
                    let op = Some((op, answer));
                    return halt(store, rental, row, now, step, &line, op);
                }
                store.answer_machine_op(op, &answer, millis(now))?;
                return Ok(Outcome::Failed { step, line });
            }
        }
        row.setup_step = Some(step.name().into());
        store.atomically(|| {
            if let Some((op, _)) = open.take() {
                store.answer_machine_op(op, "passed", millis(now))?;
            }
            store.update_rented_machine(&row)?;
            Ok::<_, StoreError>(())
        })?;
    }
    Ok(Outcome::Prepared)
}

/// Give up on `step`: record that the machine is wanted asleep and why, close
/// the open operation with its answer, and stop the machine.
fn halt(
    store: &Store,
    rental: &dyn Rental,
    mut row: RentedMachine,
    now: u64,
    step: Step,
    line: &str,
    op: Option<(i64, String)>,
) -> Result<Outcome, SetupError> {
    row.wanted = ASLEEP.into();
    row.why = format!("setup stopped at step {}: {line}", step.name());
    store.atomically(|| {
        if let Some((op, answer)) = &op {
            store.answer_machine_op(*op, answer, millis(now))?;
        }
        store.update_rented_machine(&row)
    })?;
    stopped(store, rental, &row, now)
}

fn stopped(
    store: &Store,
    rental: &dyn Rental,
    row: &RentedMachine,
    now: u64,
) -> Result<Outcome, SetupError> {
    let stopped = stop(store, rental, row, now)?;
    Ok(Outcome::Stopped {
        why: row.why.clone(),
        stopped,
    })
}
