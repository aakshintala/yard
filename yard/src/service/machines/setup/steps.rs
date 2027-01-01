//! Resumable preparation of a rented lane host (machines.md, "First-time
//! setup"): each step is a check and an action, recorded when it passes.
//!
//! Edit it for: the steps, what each sends to the machine, how a failure is
//! counted and when it stops the machine. What steps 3 to 9 send is in
//! `join.rs`. The scripts are in `deploy/rented/` and hold no secret. The pass
//! (`pass/setting_up.rs`) calls this, one look per machine at a time.
//!
//! Every attempt at an action is a `machine_ops` row, `setup:<step>`, so its
//! failures are counted across a restart. The count starts again after a stop.

use super::join::{Reach, Tool};
use super::{MADE, SETUP_OP, STOPPED_AT, SetupError, WAKE_CHECK, millis, random_key, stop};
use serde_json::Value;

use crate::ports::network::PrivateNetwork;
use crate::ports::redact::Redactor;
use crate::ports::rental::{CommandState, Failure, Input, Rental, State};
use crate::store::machine_asks::{ASLEEP, DELETED, UP};
use crate::store::machines::RentedMachine;
use crate::store::{Store, StoreError};

const USERS: &str = include_str!("../../../../deploy/rented/users.sh");
const BINARY: &str = include_str!("../../../../deploy/rented/binary.sh");
pub(super) const UNPACK: &str = include_str!("../../../../deploy/rented/unpack.py");
pub(super) const PUT_SECRET: &str = include_str!("../../../../deploy/rented/put-secret.sh");
/// A short-lived GitHub token for one repo with these permissions and no more.
pub type TokenOf<'a> = dyn Fn(&str, &Value) -> Result<String, Failure> + 'a;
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
pub(super) const FOLDER: &str = "/run/yard-setup";
const TOKEN_FILE: &str = "/run/yard-setup/github-token";

/// An action's exit code for "its unit is still running": run it again later.
pub(super) const STILL_RUNNING: i64 = 75;
/// A step that fails this often stops the machine.
const TRIES: usize = 3;
pub(super) const CHECK_SECS: u64 = 60;
pub(super) const ACTION_SECS: u64 = 600;
/// Maximum characters kept from each of the last error lines.
const LINE_CHARS: usize = 300;
/// How long the machine waits, up and paid for, for the person to sign in.
const SIGN_IN_MILLIS: i64 = 60 * 60 * 1000;
/// The file in `yard-lane`'s home by which the person says they have signed in
/// to the tools yard cannot check. `logins.sh` names it too.
const SIGNED_IN: &str = ".yard-signed-in";
/// A token with less left than this is replaced at a start.
const TOKEN_LEFT_SECS: u32 = 24 * 60 * 60;

/// The steps, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Users,
    Binary,
    Network,
    Token,
    Services,
    Clones,
    Toolchain,
    Logins,
    Check,
}

const STEPS: [Step; 9] = [
    Step::Users,
    Step::Binary,
    Step::Network,
    Step::Token,
    Step::Services,
    Step::Clones,
    Step::Toolchain,
    Step::Logins,
    Step::Check,
];

impl Step {
    pub fn name(self) -> &'static str {
        match self {
            Step::Users => "users",
            Step::Binary => "binary",
            Step::Network => "network",
            Step::Token => "token",
            Step::Services => "services",
            Step::Clones => "clones",
            Step::Toolchain => "toolchain",
            Step::Logins => "logins",
            Step::Check => "check",
        }
    }
}

/// What the steps put on the machine, and what they ask `yardd` for.
pub struct Inputs<'a> {
    /// The address the host's commits carry.
    pub email: &'a str,
    /// The `owner/name` builds come from.
    pub repo: &'a str,
    /// All 40 digits of the commit `yardd` was built from.
    pub commit: &'a str,
    /// Mints a short-lived read-only GitHub token. Asked only when it is needed.
    pub token: &'a TokenOf<'a>,
    pub network: &'a dyn PrivateNetwork,
    pub reach: Reach,
    /// `[client] url`, which the host's jobs reach `yardd` with.
    pub url: &'a str,
    /// `[identity] worker_token_days`.
    pub worker_token_days: u32,
    /// The `owner/name` of each repo the host serves.
    pub repos: &'a [String],
    /// The text of the person's own script, when the config names one.
    pub toolchain: Option<&'a str>,
    pub tools: &'a [Tool],
    /// The command that opens a terminal on the machine through the service.
    pub terminal: &'a str,
    /// Whether the host's worker is connected to `yardd` now.
    pub connected: &'a dyn Fn() -> bool,
    /// Runs a build slot on the host, or says why it could not.
    pub slot: &'a dyn Fn() -> Result<(), String>,
}

/// Where preparation stands. Nothing here holds a secret.
#[derive(Debug, PartialEq)]
pub enum Outcome {
    /// Every step has passed.
    Prepared,
    /// The machine is not up, so no step ran.
    NotUp(State),
    /// A step's action still runs on the machine: call again later.
    Running(Step),
    /// The person must sign in as `words` say: call again later.
    SignIn { words: String },
    /// A step failed, and may be tried again.
    Failed { step: Step, line: String },
    /// Yard wants the machine asleep. `why` is what the person is told: the
    /// step and its last error line. Call again until `stopped`.
    Stopped { why: String, stopped: bool },
}

/// One command's end: its exit code and last line, with secrets removed.
pub(super) struct Ended {
    pub(super) code: i64,
    pub(super) line: String,
    /// All it printed, for a program of yard's own to be read. Never shown.
    pub(super) stdout: String,
    /// More for the person when the machine stops over this.
    pub(super) advice: Option<String>,
    /// Trying again cannot help: the machine stops at once.
    pub(super) stop: bool,
}

impl Ended {
    pub(super) fn passed() -> Ended {
        Ended {
            code: 0,
            line: String::new(),
            stdout: String::new(),
            advice: None,
            stop: false,
        }
    }

    pub(super) fn failed(line: &str) -> Ended {
        Ended {
            code: 1,
            line: line.into(),
            ..Ended::passed()
        }
    }

    pub(super) fn stop(line: &str, advice: Option<String>) -> Ended {
        Ended {
            advice,
            stop: true,
            ..Ended::failed(line)
        }
    }

    /// What the person is told when the machine stops over it.
    fn words(&self) -> String {
        match &self.advice {
            Some(advice) => format!("{}\n{advice}", self.line),
            None => self.line.clone(),
        }
    }
}

pub(super) struct Host<'a> {
    pub(super) store: &'a Store,
    rental: &'a dyn Rental,
    id: &'a str,
    /// The machine's row as it was when this pass began.
    pub(super) row: RentedMachine,
    /// Yard has sent this machine a join key before.
    pub(super) joined_before: bool,
    redactor: &'a Redactor<'a>,
}

fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

pub(super) fn command(program: &str, script: &str, arguments: &[&str]) -> String {
    let mut words = vec![program.to_string(), quoted(script)];
    words.extend(arguments.iter().map(|word| quoted(word)));
    words.join(" ")
}

pub(super) fn shell(script: &str, arguments: &[&str]) -> String {
    command("/bin/sh -c", script, &[&["yard-setup"], arguments].concat())
}

impl Host<'_> {
    /// Run one command as root. `secret` is what its output must not show.
    pub(super) fn run(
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
            stdout: status.stdout,
            ..Ended::passed()
        })
    }

    pub(super) fn last_line(&self, output: &str, secret: Option<&str>) -> String {
        let held: Vec<String> = secret.into_iter().map(String::from).collect();
        match self.redactor.redact_with(output, &held) {
            Ok(clean) => {
                let lines: Vec<_> = clean
                    .lines()
                    .rev()
                    .filter(|line| !line.trim().is_empty())
                    .take(20)
                    .collect();
                if lines.is_empty() {
                    "it said nothing".into()
                } else {
                    lines
                        .into_iter()
                        .rev()
                        .map(|line| line.trim().chars().take(LINE_CHARS).collect::<String>())
                        .collect::<Vec<_>>()
                        .join("\n")
                }
            }
            Err(_) => "its output could not be cleaned, so it is not shown".into(),
        }
    }

    /// `acted` is whether the step's action has just run.
    fn check(&self, step: Step, inputs: &Inputs<'_>, acted: bool) -> Result<Ended, SetupError> {
        let command = match step {
            Step::Users => shell(USERS, &["check", inputs.email]),
            Step::Binary => shell(BINARY, &["check", inputs.commit]),
            Step::Network => return Ok(self.check_network(&inputs.reach)?),
            // A new token passes however short its whole life is set.
            Step::Token => return self.check_token(if acted { 0 } else { TOKEN_LEFT_SECS }),
            Step::Services => return Ok(self.services("check", inputs)?),
            Step::Clones => return Ok(self.check_clones(inputs.repos)?),
            Step::Toolchain => return Ok(self.check_toolchain(inputs.toolchain)?),
            Step::Logins => return Ok(self.check_logins(inputs.tools)?),
            Step::Check => return Ok(self.check_all(inputs)?),
        };
        Ok(self.run(&command, Input::new(""), CHECK_SECS, None)?)
    }

    fn act(&self, step: Step, inputs: &Inputs<'_>) -> Result<Ended, SetupError> {
        Ok(match step {
            Step::Users => {
                let command = shell(USERS, &["act", inputs.email]);
                self.run(&command, Input::new(""), ACTION_SECS, None)?
            }
            Step::Binary => self.install(inputs)?,
            Step::Network => self.join(inputs)?,
            Step::Token => self.give_token(inputs.worker_token_days)?,
            Step::Services => self.services("act", inputs)?,
            Step::Clones => self.clone(inputs)?,
            Step::Toolchain => self.toolchain(inputs.toolchain.unwrap_or_default())?,
            // Signing in is the person's, and `through` waits for it.
            Step::Logins => Ended::passed(),
            Step::Check => self.wait()?,
        })
    }

    fn install(&self, inputs: &Inputs<'_>) -> Result<Ended, Failure> {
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
        let token = (inputs.token)(
            inputs.repo,
            &serde_json::json!({"contents": "read", "actions": "read", "checks": "read"}),
        )?;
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
    through(store, rental, id, now, inputs, redactor, false)
}

/// `prepare` just after a start, before the worker is waited for: a machine
/// that lost its network identity joins again, and one whose token has under a
/// day left gets a new one. Call it until it no longer fails, then `prepare`.
pub fn wake(
    store: &Store,
    rental: &dyn Rental,
    id: i64,
    now: u64,
    inputs: &Inputs<'_>,
    redactor: &Redactor<'_>,
) -> Result<Outcome, SetupError> {
    through(store, rental, id, now, inputs, redactor, true)
}

fn through(
    store: &Store,
    rental: &dyn Rental,
    id: i64,
    now: u64,
    inputs: &Inputs<'_>,
    redactor: &Redactor<'_>,
    woken: bool,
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
        .map(|op| (op.id, op.operation.clone(), op.sent_at));
    if row.wanted == DELETED || row.leaving_step.is_some() {
        return Err(SetupError::InvalidIntent);
    }
    if row.wanted != UP {
        return stopped(store, rental, &row, now);
    }
    if open
        .as_ref()
        .is_some_and(|(_, name, _)| !name.starts_with(SETUP_OP))
    {
        return Err(SetupError::InvalidIntent);
    }
    let state = rental.read(&machine)?.state;
    if state != State::Up {
        // A stop cuts the hour to sign in short: the next start gets a new one.
        // A polled wake of a machine that stayed up does not.
        let logins = open.filter(|(_, name, _)| *name == op_of(Step::Logins));
        if let Some((op, ..)) = logins.filter(|_| state == State::Stopped) {
            store.answer_machine_op(op, "dropped", millis(now))?;
        }
        return Ok(Outcome::NotUp(state));
    }
    let wake_check = row.setup_step.as_deref() == Some(WAKE_CHECK);
    let first = match row.setup_step.as_deref() {
        // Nothing is left to set up, or only a finished host's wake checks remain.
        None | Some(WAKE_CHECK) => STEPS.len(),
        Some(MADE) => 0,
        // A saved step from a newer version or damaged record is not proof
        // that the steps this version knows have passed.
        Some(passed) => STEPS
            .iter()
            .position(|step| step.name() == passed)
            .map(|at| at + 1)
            .ok_or(SetupError::InvalidIntent)?,
    };
    // The passed steps to look at again: the two a sleep can undo, or the one
    // whose repeat was cut short.
    let mut todo: Vec<Step> = STEPS[..first]
        .iter()
        .copied()
        .filter(|step| {
            (*step == Step::Toolchain
                && (wake_check || row.setup_step.as_deref() == Some(Step::Toolchain.name())))
                || (matches!(step, Step::Network | Step::Token)
                    && (wake_check
                        || woken
                        || open
                            .as_ref()
                            .is_some_and(|(_, name, _)| *name == op_of(*step))))
        })
        .collect();
    let again = todo.len();
    todo.extend(&STEPS[first..]);
    if let Some((_, name, _)) = &open {
        let known = todo.iter().take(again + 1);
        if !known.into_iter().any(|step| op_of(*step) == *name) {
            return Err(SetupError::InvalidIntent);
        }
    }
    let host = Host {
        store,
        rental,
        id: &machine,
        joined_before: STEPS[..first].contains(&Step::Network)
            || ops.iter().any(|op| op.operation == op_of(Step::Network)),
        row: row.clone(),
        redactor,
    };
    for (at, step) in todo.into_iter().enumerate() {
        row = store
            .rented_machine(id)?
            .ok_or(SetupError::MissingMachine)?;
        if row.wanted == DELETED || row.leaving_step.is_some() || row.gone {
            return Err(SetupError::InvalidIntent);
        }
        let name = op_of(step);
        // An open row is its own step's: a wake may look at another first.
        let mut mine = open.take_if(|(_, open, _)| *open == name);
        let before = match host.check(step, inputs, false) {
            Err(SetupError::Rental(Failure::Refused(words))) => {
                let line = host.last_line(&words, None);
                let op = mine.or(open).map(|(op, ..)| (op, "refused".into()));
                return halt(store, rental, row, now, step, &line, op);
            }
            before => before?,
        };
        if before.stop {
            let op = mine.or(open).map(|(op, ..)| (op, "stopped".into()));
            return halt(store, rental, row, now, step, &before.words(), op);
        }
        if before.code != 0 {
            // One row may be open for a machine, so another step's gives way.
            if let Some((op, open_name, _)) = open.take() {
                let answer = if step == Step::Toolchain && open_name == op_of(Step::Logins) {
                    "toolchain changed"
                } else {
                    "dropped"
                };
                store.answer_machine_op(op, answer, millis(now))?;
            }
            let (op, since) = match mine {
                Some((op, _, since)) => (op, since),
                None => {
                    // A changed toolchain must not grant a fresh hour to sign in.
                    let since = if step == Step::Logins {
                        ops.iter()
                            .rev()
                            .take_while(|op| {
                                op.operation != "stop"
                                    && !(op.operation == name
                                        && matches!(
                                            op.answer.as_deref(),
                                            Some("passed" | "dropped")
                                        ))
                            })
                            .filter(|op| {
                                op.operation == name
                                    && op.answer.as_deref() == Some("toolchain changed")
                            })
                            .map(|op| op.sent_at)
                            .min()
                            .unwrap_or_else(|| millis(now))
                    } else {
                        millis(now)
                    };
                    let op = store.begin_machine_op(id, &name, &random_key()?, since)?;
                    (op, since)
                }
            };
            mine = Some((op, name.clone(), since));
            if step == Step::Logins {
                let words = format!(
                    "Terminal: `{}`.\nSign in to: {}.\nBecome yard-lane with `sudo -iu yard-lane`. {}.",
                    inputs.terminal,
                    listed(inputs.tools),
                    before.line,
                );
                let words = if inputs.tools.iter().any(|tool| tool.name == "fiber") {
                    format!(
                        "{words} Fiber needs its provider extensions installed and a running hub: as yard-lane run `fiber hub install` before signing in."
                    )
                } else {
                    words
                };
                let words = match inputs.tools.iter().any(|tool| tool.status.is_none()) {
                    true => format!(
                        "{words} When you have signed in to those yard cannot check, \
                         run `touch ~/{SIGNED_IN}` there."
                    ),
                    false => words,
                };
                if millis(now).saturating_sub(since) < SIGN_IN_MILLIS {
                    return Ok(Outcome::SignIn { words });
                }
                let line = format!("nobody signed in within an hour. {words}");
                let op = Some((op, "nobody signed in".into()));
                return halt(store, rental, row, now, step, &line, op);
            }
            // An open row stays open on a lost answer or `Busy`: the next call
            // checks before it does anything again.
            let (acted, refused) = match host.act(step, inputs) {
                Ok(acted) => (acted, false),
                Err(SetupError::Rental(Failure::Refused(words))) => {
                    (Ended::failed(&host.last_line(&words, None)), true)
                }
                Err(failure) => return Err(failure),
            };
            if acted.code == STILL_RUNNING {
                return Ok(Outcome::Running(step));
            }
            let failed = match refused {
                true => Some(acted),
                false => match host.check(step, inputs, true) {
                    Ok(again) if again.code == 0 => None,
                    Ok(again) if again.stop => Some(again),
                    Ok(again) if acted.code == 0 => Some(again),
                    Ok(_) => Some(acted),
                    Err(SetupError::Rental(Failure::Refused(words))) => {
                        let line = host.last_line(&words, None);
                        let op = Some((op, "refused".into()));
                        return halt(store, rental, row, now, step, &line, op);
                    }
                    Err(failure) => return Err(failure),
                },
            };
            if let Some(ended) = failed {
                let failures = ops
                    .iter()
                    .rev()
                    .take_while(|op| {
                        op.operation != "stop"
                            && !(op.operation == name && op.answer.as_deref() == Some("passed"))
                    })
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
                let answer = format!("failed, exit {}", ended.code);
                if refused || ended.stop || failures >= TRIES {
                    let op = Some((op, answer));
                    return halt(store, rental, row, now, step, &ended.words(), op);
                }
                store.answer_machine_op(op, &answer, millis(now))?;
                let line = ended.line;
                return Ok(Outcome::Failed { step, line });
            }
        }
        let recorded = store.atomically(|| {
            let Some(mut current) = store.rented_machine(id)? else {
                return Ok::<_, StoreError>(false);
            };
            if current.wanted == DELETED || current.leaving_step.is_some() || current.gone {
                return Ok(false);
            }
            if at >= again {
                current.setup_step = match step {
                    Step::Check => None,
                    _ => Some(step.name().into()),
                };
            }
            if let Some((op, ..)) = mine {
                store.answer_machine_op(op, "passed", millis(now))?;
            }
            store.update_rented_machine(&current)?;
            Ok(true)
        })?;
        if !recorded {
            return Err(SetupError::InvalidIntent);
        }
    }
    if wake_check {
        let cleared = store.atomically(|| {
            let Some(mut current) = store.rented_machine(id)? else {
                return Ok::<_, StoreError>(false);
            };
            if current.wanted != UP
                || current.leaving_step.is_some()
                || current.gone
                || current.setup_step.as_deref() != Some(WAKE_CHECK)
            {
                return Ok(false);
            }
            current.setup_step = None;
            store.update_rented_machine(&current)?;
            Ok(true)
        })?;
        if !cleared {
            return Err(SetupError::InvalidIntent);
        }
    }
    Ok(Outcome::Prepared)
}

fn op_of(step: Step) -> String {
    format!("{SETUP_OP}{}", step.name())
}

fn listed(tools: &[Tool]) -> String {
    let names: Vec<_> = tools
        .iter()
        .map(|tool| match tool.status {
            Some(_) => tool.name.clone(),
            None => format!("{} (yard cannot check this one)", tool.name),
        })
        .collect();
    names.join(", ")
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
    row.why = format!("{STOPPED_AT}{}: {line}", step.name());
    store.atomically(|| {
        if let Some((op, answer)) = &op {
            store.answer_machine_op(*op, answer, millis(now))?;
        }
        store.update_rented_machine(&row)
    })?;
    stopped(store, rental, &row, now)
}

/// Stop a machine whose setup ended, or go on with its stop. Call it until it
/// says `stopped`.
pub fn stopped(
    store: &Store,
    rental: &dyn Rental,
    row: &RentedMachine,
    now: u64,
) -> Result<Outcome, SetupError> {
    // Including after a restart between the third failure and its stop.
    if let Some(op) = store.open_machine_op(row.id)?
        && op.operation.starts_with(SETUP_OP)
    {
        store.answer_machine_op(op.id, "dropped", millis(now))?;
    }
    let stopped = stop(store, rental, row, now)?;
    Ok(Outcome::Stopped {
        why: row.why.clone(),
        stopped,
    })
}
