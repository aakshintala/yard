//! `GET /api/tickets`: every ticket, open or closed (D-713-1). The Tickets list draws them, and
//! Stop a lane offers the tickets a stop can reach.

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

/// One row. Each field past the title is optional or defaulted, so a console older or newer
/// than the app still gives a list.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Ticket {
    pub id: String,
    pub title: String,
    /// `flight`, `parked`, `ready`, `done`, or null for a blocked or held, unclaimed ticket.
    #[serde(default)]
    pub group: Option<String>,
    #[serde(default)]
    pub repo: String,
    /// What it is doing or waits on, in a few words.
    #[serde(default)]
    pub position: String,
    #[serde(default)]
    pub labels: Vec<String>,
    #[serde(default)]
    pub milestone: Option<String>,
    #[serde(default)]
    pub milestone_rank: Option<i64>,
    /// `urgent`, `normal` or `low`.
    #[serde(default)]
    pub priority_effective: Option<String>,
    /// `ready`, `running`, `parked`, `blocked`, `held` or `done`.
    #[serde(default)]
    pub state: Option<String>,
    /// `task` or `bug`.
    #[serde(default)]
    pub kind: Option<String>,
    /// The open pull request's number.
    #[serde(default)]
    pub pr: Option<u64>,
    #[serde(default)]
    pub hold_until: Option<i64>,
    /// The open tickets it waits on, as `t-<n>`.
    #[serde(default)]
    pub blocked_by: Vec<String>,
    /// The time of its latest event, in ms.
    #[serde(default)]
    pub updated_at: Option<i64>,
}

impl Ticket {
    /// Holds a live claim and is not parked: the tickets `stop-lane` takes, whether a job runs
    /// or the ticket waits on CI (console-api.md, `POST /api/actions/stop-lane`).
    pub fn in_flight(&self) -> bool {
        self.group.as_deref() == Some("flight")
    }

    /// Its number, the `<n>` of `t-<n>`; 0 for an id of another shape.
    pub fn number(&self) -> u64 {
        self.id
            .strip_prefix("t-")
            .and_then(|n| n.parse().ok())
            .unwrap_or(0)
    }

    /// Its state: the field, else read from the group as an older console gives it.
    pub fn state(&self) -> &str {
        match (self.state.as_deref(), self.group.as_deref()) {
            (Some(s), _) => s,
            (None, Some("flight")) => "running",
            (None, Some(g)) => g,
            (None, None) if self.hold_until.is_some() => "held",
            (None, None) => "blocked",
        }
    }

    pub fn urgent(&self) -> bool {
        self.priority_effective.as_deref() == Some("urgent")
    }

    pub fn bug(&self) -> bool {
        self.kind.as_deref() == Some("bug")
    }
}
