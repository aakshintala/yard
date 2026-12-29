//! In-memory rental for callers and shared contract tests.
use super::*;
use std::{collections::BTreeMap, sync::Mutex};

#[derive(Default)]
struct Data {
    machines: BTreeMap<String, (String, Machine)>,
    processes: BTreeMap<(String, u64), CommandStatus>,
    files: BTreeMap<String, String>,
    next: u64,
    lose_make_answer: bool,
}
#[derive(Default)]
pub struct Fake {
    data: Mutex<Data>,
}
impl Fake {
    /// Simulate a create that took effect but whose response was lost.
    pub fn lose_next_make_answer(&self) {
        self.data
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .lose_make_answer = true;
    }
    pub fn set_state(&self, id: &str, state: State) {
        if let Some((_, m)) = self
            .data
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .machines
            .get_mut(id)
        {
            m.state = state;
        }
    }
    pub fn set_file(&self, path: &str, content: &str) {
        self.data
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .files
            .insert(path.into(), content.into());
    }
}
impl Rental for Fake {
    fn make(&self, r: &Make) -> Result<Machine> {
        if r.label.is_empty() || r.key.is_empty() {
            return Err(Failure::Refused(
                "A label and idempotency key are required".into(),
            ));
        }
        let mut d = self.data.lock().unwrap_or_else(|e| e.into_inner());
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
            state: State::Starting,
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
            .data
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .machines
            .values()
            .filter(|(l, _)| l == label)
            .map(|(_, m)| m.clone())
            .collect())
    }
    fn read(&self, id: &str) -> Result<Machine> {
        self.data
            .lock()
            .unwrap_or_else(|e| e.into_inner())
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
                self.set_state(id, State::Starting);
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
        let mut d = self.data.lock().unwrap_or_else(|e| e.into_inner());
        let m = &mut d.machines.get_mut(id).ok_or(Failure::Gone)?.1;
        m.deadline = Some(ttl.to_string());
        Ok(m.clone())
    }
    fn limits(&self) -> Result<Limits> {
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
    fn run(&self, id: &str, _: &str, _: &str, _: &str, timeout: u64) -> Result<CommandStatus> {
        self.read(id)?;
        if !(1..=600).contains(&timeout) {
            return Err(Failure::Refused(
                "Command timeout must be between 1 and 600 seconds".into(),
            ));
        }
        Ok(CommandStatus {
            state: CommandState::Exited,
            exit_code: Some(0),
            stdout: String::new(),
            stderr: String::new(),
        })
    }
    fn start_command(&self, id: &str, _: &str, _: &str) -> Result<u64> {
        self.read(id)?;
        let mut d = self.data.lock().unwrap_or_else(|e| e.into_inner());
        d.next += 1;
        let p = d.next;
        d.processes.insert(
            (id.into(), p),
            CommandStatus {
                state: CommandState::Running,
                exit_code: None,
                stdout: String::new(),
                stderr: String::new(),
            },
        );
        Ok(p)
    }
    fn command(&self, id: &str, p: u64) -> Result<CommandStatus> {
        self.read(id)?;
        self.data
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .processes
            .get(&(id.into(), p))
            .cloned()
            .ok_or(Failure::Gone)
    }
    fn stop_command(&self, id: &str, p: u64) -> Result<()> {
        self.read(id)?;
        let mut d = self.data.lock().unwrap_or_else(|e| e.into_inner());
        let c = d.processes.get_mut(&(id.into(), p)).ok_or(Failure::Gone)?;
        c.state = CommandState::Exited;
        Ok(())
    }
    fn read_file(&self, id: &str, path: &str) -> Result<String> {
        self.read(id)?;
        self.data
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .files
            .get(path)
            .cloned()
            .ok_or_else(|| Failure::Refused("File not found".into()))
    }
}
