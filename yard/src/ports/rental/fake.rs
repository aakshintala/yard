//! In-memory rental for callers and shared contract tests.
use super::*;
use std::{collections::BTreeMap, sync::Mutex};

/// What a command answers at once: its exit code and output.
type Answer = fn(&str) -> (i64, String);

#[derive(Default)]
struct Data {
    machines: BTreeMap<String, (String, Machine)>,
    processes: BTreeMap<(String, u64), CommandStatus>,
    files: BTreeMap<String, String>,
    next: u64,
    lose_make_answer: bool,
    lose_start_answer: bool,
    up_at_once: bool,
    answer: Option<Answer>,
    limits: Option<Result<Limits>>,
    commands: Vec<Sent>,
}
/// A command as the rental was sent it, by `run` or `start_command`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sent {
    pub machine: String,
    pub user: String,
    pub command: String,
    pub stdin: String,
}
#[derive(Default)]
pub struct Fake {
    data: Mutex<Data>,
}
impl Fake {
    /// Simulate a create that took effect but whose response was lost.
    pub fn lose_next_make_answer(&self) {
        self.lock().lose_make_answer = true;
    }
    /// Simulate a detached start that took effect but whose response was lost.
    pub fn lose_next_start_answer(&self) {
        self.lock().lose_start_answer = true;
    }
    /// Machines made or started from now on are up at once.
    pub fn up_at_once(&self) {
        self.lock().up_at_once = true;
    }
    /// Every detached command started from now on has ended at its first read,
    /// with the exit code and output `answer` gives for its text.
    pub fn answer_at_once(&self, answer: Answer) {
        self.lock().answer = Some(answer);
    }
    pub fn set_limits(&self, limits: Result<Limits>) {
        self.lock().limits = Some(limits);
    }
    /// Every command sent, oldest first.
    pub fn commands(&self) -> Vec<Sent> {
        self.lock().commands.clone()
    }
    /// The machine and process of every detached command still running.
    pub fn running(&self) -> Vec<(String, u64)> {
        self.lock()
            .processes
            .iter()
            .filter(|(_, c)| c.state == CommandState::Running)
            .map(|(at, _)| at.clone())
            .collect()
    }
    /// End a detached command.
    pub fn finish(&self, id: &str, process: u64, exit: i64, stdout: &str) {
        self.lock().processes.insert(
            (id.into(), process),
            CommandStatus {
                state: CommandState::Exited,
                exit_code: Some(exit),
                stdout: stdout.into(),
                stderr: String::new(),
            },
        );
    }
    /// The machine is gone, as if deleted by hand.
    pub fn remove(&self, id: &str) {
        self.lock().machines.remove(id);
    }
    fn lock(&self) -> std::sync::MutexGuard<'_, Data> {
        self.data.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn set_state(&self, id: &str, state: State) {
        if let Some((_, m)) = self.lock().machines.get_mut(id) {
            m.state = state;
        }
    }
    pub fn set_file(&self, path: &str, content: &str) {
        self.lock().files.insert(path.into(), content.into());
    }
}
impl Rental for Fake {
    fn make(&self, r: &Make) -> Result<Machine> {
        if r.label.is_empty() || r.key.is_empty() {
            return Err(Failure::Refused(
                "A label and idempotency key are required".into(),
            ));
        }
        let mut d = self.lock();
        let found: Vec<_> = d
            .machines
            .values()
            .filter(|(l, _)| l == &r.label)
            .map(|(_, m)| m.clone())
            .collect();
        match found.as_slice() {
            [m] => return Ok(m.clone()),
            [] => (),
            _ => return Err(Failure::Refused("Multiple machines have the label".into())),
        }
        d.next += 1;
        let id = format!("fake-{}", d.next);
        let m = Machine {
            id: id.clone(),
            state: match d.up_at_once {
                true => State::Up,
                false => State::Starting,
            },
            size: Some(r.size.clone()),
            deadline: Some(r.deadline.to_string()),
            started: None,
            stopped_reason: None,
            created: None,
            billing_multiplier: None,
        };
        d.machines.insert(id, (r.label.clone(), m.clone()));
        if std::mem::take(&mut d.lose_make_answer) {
            Err(Failure::NoAnswer)
        } else {
            Ok(m)
        }
    }
    fn find(&self, label: &str) -> Result<Vec<Machine>> {
        Ok(self
            .lock()
            .machines
            .values()
            .filter(|(l, _)| l == label)
            .map(|(_, m)| m.clone())
            .collect())
    }
    fn read(&self, id: &str) -> Result<Machine> {
        self.lock()
            .machines
            .get(id)
            .map(|(_, m)| m.clone())
            .ok_or(Failure::Gone)
    }
    fn start(&self, id: &str, deadline: u64) -> Result<Machine> {
        let m = self.read(id)?;
        match m.state {
            State::Stopping => Err(Failure::Busy(None)),
            State::Stopped => {
                remaining(deadline)?;
                let up = self.lock().up_at_once;
                self.set_state(id, if up { State::Up } else { State::Starting });
                self.set_deadline(id, deadline)
            }
            State::Up | State::Starting => Ok(m),
            _ => Err(Failure::Refused("Machine is not stopped".into())),
        }
    }
    fn stop(&self, id: &str) -> Result<Machine> {
        let m = self.read(id)?;
        if !matches!(m.state, State::Stopping | State::Stopped) {
            self.set_state(id, State::Stopping);
        }
        self.read(id)
    }
    fn set_deadline(&self, id: &str, ttl: u64) -> Result<Machine> {
        self.read(id)?;
        remaining(ttl)?;
        let mut d = self.lock();
        let m = &mut d.machines.get_mut(id).ok_or(Failure::Gone)?.1;
        m.deadline = Some(ttl.to_string());
        Ok(m.clone())
    }
    fn limits(&self) -> Result<Limits> {
        if let Some(limits) = self.lock().limits.clone() {
            return limits;
        }
        Ok(Limits {
            hours_remaining: Some(100.0),
            period_end: Some("2027-01-01".into()),
            hourly_dollars: Some(0.036),
        })
    }
    fn cost(&self, id: &str, _: &str, _: &str) -> Result<Option<f64>> {
        self.read(id)?;
        Ok(Some(0.0))
    }
    fn price(&self, size: &str) -> Result<Option<f64>> {
        let multiplier = match size {
            "small" => 0.5,
            "default" => 1.0,
            "large" => 2.0,
            "xlarge" => 50.0 / 9.0,
            _ => return Err(Failure::Refused("Unknown machine size".into())),
        };
        Ok(Some(0.036 * multiplier))
    }
    fn run(
        &self,
        id: &str,
        command: &str,
        user: &str,
        stdin: &str,
        timeout: u64,
    ) -> Result<CommandStatus> {
        self.read(id)?;
        if !(1..=600).contains(&timeout) {
            return Err(Failure::Refused(
                "Command timeout must be between 1 and 600 seconds".into(),
            ));
        }
        self.lock().commands.push(Sent {
            machine: id.into(),
            user: user.into(),
            command: command.into(),
            stdin: stdin.into(),
        });
        Ok(CommandStatus {
            state: CommandState::Exited,
            exit_code: Some(0),
            stdout: String::new(),
            stderr: String::new(),
        })
    }
    fn start_command(&self, id: &str, command: &str, user: &str) -> Result<u64> {
        self.read(id)?;
        let mut d = self.lock();
        d.commands.push(Sent {
            machine: id.into(),
            user: user.into(),
            command: command.into(),
            stdin: String::new(),
        });
        d.next += 1;
        let p = d.next;
        let ended = d.answer.map(|answer| answer(command));
        d.processes.insert(
            (id.into(), p),
            CommandStatus {
                state: match ended {
                    Some(_) => CommandState::Exited,
                    None => CommandState::Running,
                },
                exit_code: ended.as_ref().map(|(exit, _)| *exit),
                stdout: ended.map(|(_, stdout)| stdout).unwrap_or_default(),
                stderr: String::new(),
            },
        );
        if std::mem::take(&mut d.lose_start_answer) {
            return Err(Failure::NoAnswer);
        }
        Ok(p)
    }
    fn command(&self, id: &str, p: u64) -> Result<CommandStatus> {
        self.read(id)?;
        self.lock()
            .processes
            .get(&(id.into(), p))
            .cloned()
            .ok_or(Failure::Gone)
    }
    fn stop_command(&self, id: &str, p: u64) -> Result<()> {
        self.read(id)?;
        let mut d = self.lock();
        let c = d.processes.get_mut(&(id.into(), p)).ok_or(Failure::Gone)?;
        c.state = CommandState::Exited;
        Ok(())
    }
    fn read_file(&self, id: &str, path: &str) -> Result<String> {
        self.read(id)?;
        self.lock()
            .files
            .get(path)
            .cloned()
            .ok_or_else(|| Failure::Refused("File not found".into()))
    }
}
