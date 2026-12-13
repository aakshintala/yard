//! `GET /api/tickets`: Stop a lane offers the tickets a stop can reach.

use serde::Deserialize;

use super::{Fetch, ReadError};

/// `GET <origin>/api/tickets`.
pub fn get(fetch: &dyn Fetch, origin: &str) -> Result<Vec<Ticket>, ReadError> {
    let read: Tickets = super::read(fetch, &format!("{origin}/api/tickets"))?;
    Ok(read.tickets)
}

#[derive(Deserialize)]
struct Tickets {
    tickets: Vec<Ticket>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Ticket {
    pub id: String,
    pub title: String,
    /// `flight`, `parked`, `ready` or `done`.
    pub group: String,
}

impl Ticket {
    /// Holds a live claim and is not parked: the tickets `stop-lane` takes, whether a job runs
    /// or the ticket waits on CI (console-api.md, `POST /api/actions/stop-lane`).
    pub fn in_flight(&self) -> bool {
        self.group == "flight"
    }
}
