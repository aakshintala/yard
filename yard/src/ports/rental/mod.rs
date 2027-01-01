//! Rental service facts and operations for isolated check machines.
//! A lost answer to a changing call means it may have happened. In particular,
//! a lost command start must not be blindly repeated.

pub mod boat;
pub mod fake;

pub use crate::values::rental::{Failure, Result};

fn remaining(deadline: u64) -> Result<u64> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| Failure::NoAnswer)?
        .as_secs();
    deadline
        .checked_sub(now)
        .filter(|n| *n > 0)
        .ok_or_else(|| Failure::Refused("Deadline has passed".into()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Starting,
    Up,
    Stopping,
    Stopped,
    Deleting,
    Failed,
    Unknown,
}
#[derive(Debug, Clone, PartialEq)]
pub struct Machine {
    pub id: String,
    pub state: State,
    pub size: Option<String>,
    pub deadline: Option<String>,
    pub started: Option<String>,
    pub stopped_reason: Option<String>,
    pub created: Option<String>,
    pub billing_multiplier: Option<f64>,
}
impl Machine {
    /// `deadline` in Unix milliseconds: stated as Unix seconds or in RFC 3339,
    /// UTC. `None` for any other form.
    pub fn deadline_ms(&self) -> Option<i64> {
        let text = self.deadline.as_deref()?;
        if let Ok(seconds) = text.parse::<i64>() {
            return seconds.checked_mul(1000);
        }
        let whole = text.split(['.', 'Z']).next()?;
        crate::store::parse_stamp(&format!("{whole}Z"))
            .filter(|_| text.ends_with('Z'))
            .map(|at| at.0)
    }
}
#[derive(Debug, Clone)]
pub struct Make {
    pub name: String,
    pub label: String,
    pub size: String,
    /// Requested disk in decimal GB, or the service default.
    pub disk_gb: Option<u64>,
    pub key: String,
    /// Absolute Unix deadline in seconds; retries must not extend it.
    pub deadline: u64,
}
pub use crate::values::rental::Limits;
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandStatus {
    pub state: CommandState,
    pub exit_code: Option<i64>,
    pub stdout: String,
    pub stderr: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandState {
    Running,
    Exited,
    Lost,
    Unknown,
}

/// Sensitive standard input: formatting never reveals its contents.
#[derive(Clone, Copy)]
pub struct Input<'a>(&'a [u8]);
impl<'a> Input<'a> {
    pub fn new(value: &'a str) -> Self {
        Self(value.as_bytes())
    }
    pub fn from_bytes(value: &'a [u8]) -> Self {
        Self(value)
    }
    pub fn expose(self) -> &'a [u8] {
        self.0
    }
}
impl std::fmt::Debug for Input<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[redacted]")
    }
}
impl std::fmt::Display for Input<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[redacted]")
    }
}

/// Fixed service capabilities; absent values are not stated by the adapter.
#[derive(Debug, Clone, PartialEq)]
pub struct Facts {
    pub disk_retention_days: Option<u64>,
    pub max_deadline_seconds: Option<u64>,
    pub sizes: Vec<(String, Option<f64>)>,
    /// What each start costs beside its hours, in dollars.
    pub start_charge: f64,
    /// The command that opens a terminal on a machine, before its id.
    pub terminal: String,
}
/// Current service prices; absent values mean the service did not state them.
#[derive(Debug, Clone, PartialEq)]
pub struct Price {
    pub hourly: Option<f64>,
    pub stopped_monthly: Option<f64>,
    pub plan: Option<String>,
}

pub trait Rental: Send + Sync {
    /// Look up the label before every create. Multiple matches are refused,
    /// never guessed away; the caller must resolve them.
    fn make(&self, request: &Make) -> Result<Machine>;
    fn find(&self, label: &str) -> Result<Vec<Machine>>;
    fn read(&self, id: &str) -> Result<Machine>;
    fn start(&self, id: &str, deadline: u64) -> Result<Machine>;
    fn stop(&self, id: &str) -> Result<Machine>;
    /// The confirmation must equal the id. Gone is success to the caller.
    fn delete(&self, id: &str, confirmation: &str) -> Result<State>;
    fn set_deadline(&self, id: &str, deadline: u64) -> Result<Machine>;
    fn limits(&self) -> Result<Limits>;
    /// Dollars the machine has cost from `since` to `until`, with the storage
    /// charged so far; `None` when the service has no such figure.
    fn cost(&self, id: &str, since: &str, until: &str) -> Result<Option<f64>>;
    fn price(&self, size: &str) -> Result<Option<f64>>;
    fn price_details(&self, size: &str) -> Result<Price>;
    fn facts(&self) -> Facts;
    /// The longest deadline this account may ask for now, in seconds: less
    /// than [`Facts::max_deadline_seconds`] on a free trial.
    fn longest_deadline(&self) -> Result<Option<u64>>;
    fn run(
        &self,
        id: &str,
        command: &str,
        user: &str,
        stdin: Input<'_>,
        timeout_seconds: u64,
    ) -> Result<CommandStatus>;
    fn start_command(&self, id: &str, command: &str, user: &str) -> Result<u64>;
    fn command(&self, id: &str, process: u64) -> Result<CommandStatus>;
    fn stop_command(&self, id: &str, process: u64) -> Result<()>;
    fn read_file(&self, id: &str, path: &str) -> Result<String>;
}

#[cfg(test)]
mod tests;
