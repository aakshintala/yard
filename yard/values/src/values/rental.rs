//! Passive rental limits and failures shared with storage. Operations stay in the port.

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    Refused(String),
    Busy(Option<u64>),
    Gone,
    NoAnswer,
}
pub type Result<T> = std::result::Result<T, Failure>;

#[derive(Debug, Clone, PartialEq)]
pub struct Limits {
    pub hours_remaining: Option<f64>,
    pub period_end: Option<String>,
    pub hourly_dollars: Option<f64>,
}
