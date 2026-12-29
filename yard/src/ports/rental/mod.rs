//! Rental service facts and operations for isolated check machines.
//! A lost answer to a changing call means it may have happened. In particular,
//! a lost command start must not be blindly repeated.

pub mod boat;
pub mod fake;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    Refused(String),
    Busy(Option<u64>),
    Gone,
    NoAnswer,
}
pub type Result<T> = std::result::Result<T, Failure>;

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
#[derive(Debug, Clone)]
pub struct Make {
    pub name: String,
    pub label: String,
    pub size: String,
    pub key: String,
    /// Absolute Unix deadline in seconds; retries must not extend it.
    pub deadline: u64,
}
#[derive(Debug, Clone, PartialEq)]
pub struct Limits {
    pub hours_remaining: Option<f64>,
    pub period_end: Option<String>,
    pub hourly_dollars: Option<f64>,
}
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

pub trait Rental: Send + Sync {
    /// Look up the label before every create. Multiple matches are refused,
    /// never guessed away; the caller must resolve them.
    fn make(&self, request: &Make) -> Result<Machine>;
    fn find(&self, label: &str) -> Result<Vec<Machine>>;
    fn read(&self, id: &str) -> Result<Machine>;
    fn start(&self, id: &str, deadline: u64) -> Result<Machine>;
    fn stop(&self, id: &str) -> Result<Machine>;
    fn set_deadline(&self, id: &str, deadline: u64) -> Result<Machine>;
    fn limits(&self) -> Result<Limits>;
    fn cost(&self, id: &str, since: &str, until: &str) -> Result<Option<f64>>;
    fn price(&self, size: &str) -> Result<Option<f64>>;
    fn run(
        &self,
        id: &str,
        command: &str,
        user: &str,
        stdin: &str,
        timeout_seconds: u64,
    ) -> Result<CommandStatus>;
    fn start_command(&self, id: &str, command: &str, user: &str) -> Result<u64>;
    fn command(&self, id: &str, process: u64) -> Result<CommandStatus>;
    fn stop_command(&self, id: &str, process: u64) -> Result<()>;
    fn read_file(&self, id: &str, path: &str) -> Result<String>;
}

#[cfg(test)]
mod tests;
