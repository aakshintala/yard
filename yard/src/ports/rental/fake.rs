//! In-memory rental for callers and shared contract tests.
use super::*;
use std::{
    collections::{BTreeMap, VecDeque},
    sync::Mutex,
};

/// What a command answers at once: its exit code and output.
type Answer = fn(&str) -> (i64, String);

type ByCommand = Box<dyn FnMut(&Sent) -> Result<CommandStatus> + Send>;

#[derive(Default)]
struct Data {
    machines: BTreeMap<String, (String, Machine)>,
    processes: BTreeMap<(String, u64), CommandStatus>,
    files: BTreeMap<String, String>,
    next: u64,
    lose_make_answer: bool,
    lose_start_answer: bool,
    lose_machine_start_answer: bool,
    refuse_machine_start: Option<String>,
    lose_stop_answer: bool,
    lose_delete_answer: bool,
    refuse_deletes: Option<String>,
    slow_deletes: bool,
    busy: Option<u64>,
    now: Option<u64>,
    up_at_once: bool,
    answer: Option<Answer>,
    run_answers: VecDeque<Result<CommandStatus>>,
    by_command: Option<ByCommand>,
    limits: Option<Result<Limits>>,
    stopped_monthly: Option<f64>,
    plan: Option<String>,
    longest_deadline: Option<u64>,
    commands: Vec<Sent>,
    silent: bool,
    no_price: bool,
    cost: Option<Result<Option<f64>>>,
    start_charge: f64,
}
/// A command as the rental was sent it, by `run` or `start_command`.
#[derive(Clone, PartialEq, Eq)]
pub struct Sent {
    pub machine: String,
    pub user: String,
    pub command: String,
    pub stdin: String,
    /// Exact bytes sent, even when they are not UTF-8.
    pub stdin_bytes: Vec<u8>,
}
impl std::fmt::Debug for Sent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Sent")
            .field("machine", &self.machine)
            .field("user", &self.user)
            .field("command", &self.command)
            .field("stdin", &"[redacted]")
            .finish()
    }
}
#[derive(Default)]
pub struct Fake {
    data: Mutex<Data>,
    hung: Mutex<()>,
}
impl Data {
    fn remaining(&self, deadline: u64) -> Result<u64> {
        match self.now {
            Some(now) => deadline
                .checked_sub(now)
                .filter(|n| *n > 0)
                .ok_or_else(|| Failure::Refused("Deadline has passed".into())),
            None => remaining(deadline),
        }
    }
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
    /// Lose the next response after the indicated machine operation takes effect.
    pub fn lose_next_machine_start_answer(&self) {
        self.lock().lose_machine_start_answer = true;
    }
    /// Refuse the next start of a stopped machine, for `reason`.
    pub fn refuse_next_machine_start(&self, reason: &str) {
        self.lock().refuse_machine_start = Some(reason.into());
    }
    pub fn lose_next_stop_answer(&self) {
        self.lock().lose_stop_answer = true;
    }
    pub fn lose_next_delete_answer(&self) {
        self.lock().lose_delete_answer = true;
    }
    /// Refuse every delete for this reason; none stops that.
    pub fn refuse_deletes(&self, why: Option<&str>) {
        self.lock().refuse_deletes = why.map(String::from);
    }
    /// A deleted machine stays `deleting` until it is removed by hand.
    pub fn slow_deletes(&self) {
        self.lock().slow_deletes = true;
    }
    /// Make the next changing machine operation report a wait without doing it.
    pub fn busy_next(&self, seconds: u64) {
        self.lock().busy = Some(seconds);
    }
    /// Give no answer to any machine operation, and do none of them.
    pub fn silence(&self, silent: bool) {
        self.lock().silent = silent;
    }
    /// State no hourly price.
    pub fn hide_price(&self, hidden: bool) {
        self.lock().no_price = hidden;
    }
    /// Answer every read of the month's cost so.
    pub fn set_cost(&self, cost: Result<Option<f64>>) {
        self.lock().cost = Some(cost);
    }
    /// Charge this for every start.
    pub fn charge_starts(&self, dollars: f64) {
        self.lock().start_charge = dollars;
    }
    /// Set the test clock and stop machines whose absolute deadlines have passed.
    pub fn set_time(&self, now: u64) {
        let mut d = self.lock();
        d.now = Some(now);
        for (_, machine) in d.machines.values_mut() {
            if matches!(machine.state, State::Starting | State::Up | State::Stopping)
                && machine
                    .deadline
                    .as_ref()
                    .and_then(|s| s.parse::<u64>().ok())
                    .is_some_and(|t| t <= now)
            {
                machine.state = State::Stopped;
            }
        }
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
    /// Queue an answer to a synchronous command, including a lost answer.
    /// Once the queue is empty commands again succeed by default.
    pub fn queue_run_answer(&self, answer: Result<CommandStatus>) {
        self.lock().run_answers.push_back(answer);
    }
    /// Answer every `run` that finds no queued answer from what it was sent.
    pub fn answer_runs(&self, answer: impl FnMut(&Sent) -> Result<CommandStatus> + Send + 'static) {
        self.lock().by_command = Some(Box::new(answer));
    }
    pub fn set_limits(&self, limits: Result<Limits>) {
        self.lock().limits = Some(limits);
    }
    /// The account's longest deadline, below the service's own.
    pub fn allow_deadline(&self, seconds: u64) {
        self.lock().longest_deadline = Some(seconds);
    }
    /// The storage price and plan the service states; neither until this.
    pub fn set_terms(&self, stopped_monthly: Option<f64>, plan: Option<&str>) {
        let mut data = self.lock();
        data.stopped_monthly = stopped_monthly;
        data.plan = plan.map(String::from);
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
    /// Add an externally created machine, including a duplicate label.
    pub fn insert_machine(&self, label: String, machine: Machine) {
        self.lock()
            .machines
            .insert(machine.id.clone(), (label, machine));
    }
    /// The machine is gone, as if deleted by hand.
    pub fn remove(&self, id: &str) {
        self.lock().machines.remove(id);
    }
    /// Hold every read back until the guard is dropped, as a service that
    /// hangs does.
    pub fn hang(&self) -> std::sync::MutexGuard<'_, ()> {
        self.hung.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn answers(&self) -> Result<()> {
        match self.lock().silent {
            true => Err(Failure::NoAnswer),
            false => Ok(()),
        }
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
        if let Some(wait) = d.busy.take() {
            return Err(Failure::Busy(Some(wait)));
        }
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
        d.remaining(r.deadline)?;
        let id = loop {
            d.next += 1;
            let id = format!("fake-{}", d.next);
            if !d.machines.contains_key(&id) {
                break id;
            }
        };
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
        self.answers()?;
        Ok(self
            .lock()
            .machines
            .values()
            .filter(|(l, _)| l == label)
            .map(|(_, m)| m.clone())
            .collect())
    }
    fn read(&self, id: &str) -> Result<Machine> {
        drop(self.hung.lock());
        self.answers()?;
        self.lock()
            .machines
            .get(id)
            .map(|(_, m)| m.clone())
            .ok_or(Failure::Gone)
    }
    fn start(&self, id: &str, deadline: u64) -> Result<Machine> {
        self.answers()?;
        let mut d = self.lock();
        if let Some(wait) = d.busy.take() {
            return Err(Failure::Busy(Some(wait)));
        }
        let state = d.machines.get(id).ok_or(Failure::Gone)?.1.state;
        match state {
            State::Stopping => Err(Failure::Busy(None)),
            State::Stopped => {
                if let Some(reason) = d.refuse_machine_start.take() {
                    return Err(Failure::Refused(reason));
                }
                d.remaining(deadline)?;
                let state = if d.up_at_once {
                    State::Up
                } else {
                    State::Starting
                };
                let m = &mut d.machines.get_mut(id).ok_or(Failure::Gone)?.1;
                m.state = state;
                m.deadline = Some(deadline.to_string());
                let result = m.clone();
                if std::mem::take(&mut d.lose_machine_start_answer) {
                    Err(Failure::NoAnswer)
                } else {
                    Ok(result)
                }
            }
            State::Up | State::Starting => Ok(d.machines.get(id).ok_or(Failure::Gone)?.1.clone()),
            _ => Err(Failure::Refused("Machine is not stopped".into())),
        }
    }
    fn stop(&self, id: &str) -> Result<Machine> {
        self.answers()?;
        if let Some(wait) = self.lock().busy.take() {
            return Err(Failure::Busy(Some(wait)));
        }
        let m = self.read(id)?;
        if !matches!(m.state, State::Stopping | State::Stopped) {
            self.set_state(id, State::Stopping);
        }
        if std::mem::take(&mut self.lock().lose_stop_answer) {
            return Err(Failure::NoAnswer);
        }
        self.read(id)
    }
    fn delete(&self, id: &str, confirmation: &str) -> Result<State> {
        if id != confirmation {
            return Err(Failure::Refused(
                "Confirmation does not match machine".into(),
            ));
        }
        let mut d = self.lock();
        if let Some(wait) = d.busy.take() {
            return Err(Failure::Busy(Some(wait)));
        }
        if let Some(why) = &d.refuse_deletes {
            return Err(Failure::Refused(why.clone()));
        }
        if d.slow_deletes {
            let (_, machine) = d.machines.get_mut(id).ok_or(Failure::Gone)?;
            machine.state = State::Deleting;
        } else if d.machines.remove(id).is_none() {
            return Err(Failure::Gone);
        }
        if std::mem::take(&mut d.lose_delete_answer) {
            Err(Failure::NoAnswer)
        } else {
            Ok(State::Deleting)
        }
    }
    fn set_deadline(&self, id: &str, ttl: u64) -> Result<Machine> {
        self.answers()?;
        let mut d = self.lock();
        if !d.machines.contains_key(id) {
            return Err(Failure::Gone);
        }
        d.remaining(ttl)?;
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
        self.lock().cost.clone().unwrap_or(Ok(Some(0.0)))
    }
    fn price(&self, size: &str) -> Result<Option<f64>> {
        self.answers()?;
        let multiplier = match size {
            "small" => 0.5,
            "default" => 1.0,
            "large" => 2.0,
            "xlarge" => 50.0 / 9.0,
            _ => return Err(Failure::Refused("Unknown machine size".into())),
        };
        if self.lock().no_price {
            return Ok(None);
        }
        Ok(self.limits()?.hourly_dollars.map(|rate| rate * multiplier))
    }
    fn price_details(&self, size: &str) -> Result<Price> {
        let hourly = self.price(size)?;
        let data = self.lock();
        Ok(Price {
            hourly,
            stopped_monthly: data.stopped_monthly,
            plan: data.plan.clone(),
        })
    }
    fn longest_deadline(&self) -> Result<Option<u64>> {
        self.answers()?;
        self.limits()?;
        let account = self.lock().longest_deadline;
        Ok(account.or(self.facts().max_deadline_seconds))
    }
    fn facts(&self) -> Facts {
        Facts {
            terminal: "rental ssh".into(),
            disk_retention_days: Some(14),
            max_deadline_seconds: Some(30 * 24 * 60 * 60),
            start_charge: self.lock().start_charge,
            sizes: [
                ("small", 0.5),
                ("default", 1.0),
                ("large", 2.0),
                ("xlarge", 50.0 / 9.0),
            ]
            .into_iter()
            .map(|(s, n)| (s.into(), Some(n)))
            .collect(),
        }
    }
    fn run(
        &self,
        id: &str,
        command: &str,
        user: &str,
        stdin: Input<'_>,
        timeout: u64,
    ) -> Result<CommandStatus> {
        self.read(id)?;
        if !(1..=600).contains(&timeout) {
            return Err(Failure::Refused(
                "Command timeout must be between 1 and 600 seconds".into(),
            ));
        }
        let mut data = self.lock();
        let sent = Sent {
            machine: id.into(),
            user: user.into(),
            command: command.into(),
            stdin: String::from_utf8_lossy(stdin.expose()).into_owned(),
            stdin_bytes: stdin.expose().to_vec(),
        };
        data.commands.push(sent.clone());
        if let Some(answer) = data.run_answers.pop_front() {
            return answer;
        }
        match &mut data.by_command {
            Some(answer) => answer(&sent),
            None => Ok(CommandStatus {
                state: CommandState::Exited,
                exit_code: Some(0),
                stdout: String::new(),
                stderr: String::new(),
            }),
        }
    }
    fn start_command(&self, id: &str, command: &str, user: &str) -> Result<u64> {
        self.read(id)?;
        let mut d = self.lock();
        d.commands.push(Sent {
            machine: id.into(),
            user: user.into(),
            command: command.into(),
            stdin: String::new(),
            stdin_bytes: Vec::new(),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_refuses_a_past_deadline_without_replacing_an_existing_machine() {
        let fake = Fake::default();
        fake.set_time(100);
        fake.insert_machine(
            "other".into(),
            Machine {
                id: "fake-1".into(),
                state: State::Stopped,
                size: None,
                deadline: None,
                started: None,
                stopped_reason: None,
                created: None,
                billing_multiplier: None,
            },
        );
        let mut request = Make {
            name: "host".into(),
            label: "label".into(),
            size: "default".into(),
            disk_gb: None,
            key: "key".into(),
            deadline: 100,
        };
        assert!(matches!(fake.make(&request), Err(Failure::Refused(_))));
        assert!(fake.find("label").unwrap().is_empty());
        request.deadline = 101;
        assert_eq!(fake.make(&request).unwrap().id, "fake-2");
        assert_eq!(fake.find("other").unwrap()[0].id, "fake-1");
        fake.set_time(101);
        assert_eq!(fake.find("label").unwrap()[0].state, State::Stopped);
    }

    #[test]
    fn synchronous_commands_can_fail_or_lose_an_answer_in_order() {
        let fake = Fake::default();
        fake.insert_machine(
            "label".into(),
            Machine {
                id: "machine".into(),
                state: State::Up,
                size: None,
                deadline: None,
                started: None,
                stopped_reason: None,
                created: None,
                billing_multiplier: None,
            },
        );
        let failed = CommandStatus {
            state: CommandState::Exited,
            exit_code: Some(1),
            stdout: String::new(),
            stderr: "not ready".into(),
        };
        fake.queue_run_answer(Ok(failed.clone()));
        fake.queue_run_answer(Err(Failure::NoAnswer));
        let run = || fake.run("machine", "prepare", "root", Input::new("secret"), 60);
        assert_eq!(run(), Ok(failed));
        assert_eq!(run(), Err(Failure::NoAnswer));
        assert_eq!(run().unwrap().exit_code, Some(0));
        assert_eq!(fake.commands().len(), 3);
        assert!(!format!("{:?}", fake.commands()).contains("secret"));
    }
}
