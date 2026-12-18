//! `GET /api/rounds`: fix rounds and their causes, parks, waits, where waiting went and the
//! tickets that blocked others, over the last 7 days (console-api.md, "GET /api/rounds"). System
//! draws it under its own read (`ui/rounds.rs`).

use serde::Deserialize;

use super::{Fetch, ReadError};

/// `GET <origin>/api/rounds`: the default window, 7 days.
pub fn get(fetch: &dyn Fetch, origin: &str) -> Result<Rounds, ReadError> {
    super::read(fetch, &format!("{origin}/api/rounds"))
}

/// The fields System draws.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Rounds {
    /// Tickets merged in the window.
    #[serde(default)]
    pub tickets: u32,
    #[serde(default)]
    pub per_ticket: Vec<Bucket>,
    #[serde(default)]
    pub by_cause: Vec<Cause>,
    #[serde(default)]
    pub parks: Vec<Park>,
    #[serde(default)]
    pub waits: Vec<Wait>,
    #[serde(default)]
    pub waits_from: i64,
    #[serde(default)]
    pub held: Vec<Held>,
    #[serde(default)]
    pub held_from: i64,
    #[serde(default)]
    pub unseen_secs: u64,
    #[serde(default)]
    pub blocked: Vec<Blocked>,
    #[serde(default)]
    pub blocked_from: i64,
    #[serde(default)]
    pub unassisted: Unassisted,
}

/// Tickets with `rounds` fix rounds: `0`, `1`, `2`, `3` or `4+`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Bucket {
    pub rounds: String,
    pub tickets: u32,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Cause {
    pub cause: String,
    /// One decimal place.
    pub rounds: f64,
    /// Whole percent of every fix round in the window.
    pub share: u32,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Park {
    pub reason: String,
    pub count: u32,
    pub median_secs: u64,
    pub p90_secs: u64,
    pub repeat_share: u32,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Wait {
    pub condition: String,
    pub opened: u32,
    pub open_secs: u64,
    pub peak_tickets: u32,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Held {
    pub reason: String,
    #[serde(default)]
    pub host: Option<String>,
    pub tickets: u32,
    pub total_secs: u64,
    pub median_secs: u64,
    pub p90_secs: u64,
    pub peak_tickets: u32,
    pub lane_secs: u64,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Blocked {
    pub ticket: String,
    pub title: String,
    pub state: String,
    pub tickets: u32,
    pub total_secs: u64,
    pub sole_secs: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Unassisted {
    pub count: u32,
    pub total: u32,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::rounds::ROUNDS;

    #[test]
    fn the_fixture_reads() {
        let r: Rounds = serde_json::from_str(ROUNDS).unwrap();
        assert_eq!(
            (r.tickets, r.by_cause.len(), r.held.len(), r.blocked.len()),
            (3, 4, 2, 1)
        );
        assert_eq!(r.held[0].host.as_deref(), Some("box"));
        assert_eq!(r.unassisted, Unassisted { count: 2, total: 3 });
    }
}
