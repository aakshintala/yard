//! `GET /api/rounds`: fix rounds and their causes, parks, waits, where waiting went and the
//! tickets that blocked others, over the last 7 days (console-api.md, "GET /api/rounds"). System
//! draws it under its own read (`ui/rounds.rs`).

use serde::Deserialize;

use super::{Fetch, ReadError};

/// `GET <origin>/api/rounds`: the default window, 7 days.
pub(crate) fn get(fetch: &dyn Fetch, origin: &str) -> Result<Rounds, ReadError> {
    super::read(fetch, &format!("{origin}/api/rounds"))
}

/// The fields System draws.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Rounds {
    /// Tickets merged in the window.
    pub(crate) tickets: u32,
    pub(crate) per_ticket: Vec<Bucket>,
    pub(crate) by_cause: Vec<Cause>,
    pub(crate) parks: Vec<Park>,
    pub(crate) waits: Vec<Wait>,
    pub(crate) waits_from: i64,
    pub(crate) held: Vec<Held>,
    pub(crate) held_from: i64,
    pub(crate) unseen_secs: u64,
    pub(crate) blocked: Vec<Blocked>,
    pub(crate) blocked_from: i64,
    pub(crate) unassisted: Unassisted,
}

/// Tickets with `rounds` fix rounds: `0`, `1`, `2`, `3` or `4+`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Bucket {
    pub(crate) rounds: String,
    pub(crate) tickets: u32,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Cause {
    pub(crate) cause: String,
    /// One decimal place.
    pub(crate) rounds: f64,
    /// Whole percent of every fix round in the window.
    pub(crate) share: u32,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Park {
    pub(crate) reason: String,
    pub(crate) count: u32,
    pub(crate) median_secs: u64,
    pub(crate) p90_secs: u64,
    pub(crate) repeat_share: u32,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Wait {
    pub(crate) condition: String,
    pub(crate) opened: u32,
    pub(crate) open_secs: u64,
    pub(crate) peak_tickets: u32,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Held {
    pub(crate) reason: String,
    #[serde(default)]
    pub(crate) host: Option<String>,
    pub(crate) tickets: u32,
    pub(crate) total_secs: u64,
    pub(crate) median_secs: u64,
    pub(crate) p90_secs: u64,
    pub(crate) peak_tickets: u32,
    pub(crate) lane_secs: u64,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Blocked {
    pub(crate) ticket: String,
    pub(crate) title: String,
    pub(crate) state: String,
    pub(crate) tickets: u32,
    pub(crate) total_secs: u64,
    pub(crate) sole_secs: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub(crate) struct Unassisted {
    pub(crate) count: u32,
    pub(crate) total: u32,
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
