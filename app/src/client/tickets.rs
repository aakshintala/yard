//! `GET /api/tickets`: the open tickets (D-713-1), and on request the closed ones a page of 50
//! at a time (t-1189, D-1189-1). The Tickets list draws them, and Stop a lane offers the
//! tickets a stop can reach.

use serde::Deserialize;

use super::{Fetch, ReadError};

/// `GET <origin>/api/tickets`.
pub(crate) fn get(fetch: &dyn Fetch, origin: &str) -> Result<Vec<Ticket>, ReadError> {
    let read: Tickets = super::read_slow(fetch, &format!("{origin}/api/tickets"))?;
    Ok(read.tickets)
}

/// `GET <origin>/api/tickets?state=closed`: one page of closed tickets, newest close first, of the
/// repository `repo` (`owner/name`) alone when given and after the ticket `before` names when
/// given, and the cursor for the next page (`None` on the last).
pub(crate) fn closed(
    fetch: &dyn Fetch,
    origin: &str,
    repo: Option<&str>,
    before: Option<&str>,
) -> Result<(Vec<Ticket>, Option<String>), ReadError> {
    let mut url = format!("{origin}/api/tickets?state=closed");
    // An `owner/name` is made of letters, digits, `-`, `_`, `.` and the slash, all safe here.
    if let Some(repo) = repo {
        url.push_str(&format!("&repo={repo}"));
    }
    if let Some(id) = before {
        url.push_str(&format!("&before={id}"));
    }
    let read: Tickets = super::read_slow(fetch, &url)?;
    Ok((read.tickets, read.next_before))
}

#[derive(Deserialize)]
struct Tickets {
    tickets: Vec<Ticket>,
    #[serde(default)]
    next_before: Option<String>,
}

/// One row. Each field past the title is optional or defaulted, so a console older or newer
/// than the app still gives a list.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Ticket {
    pub(crate) id: String,
    pub(crate) title: String,
    /// One plain line on what it changes for the owner, or null for a ticket filed before
    /// summaries (t-1180): then no summary line shows, never the title again.
    #[serde(default)]
    pub(crate) summary: Option<String>,
    /// Whether the owner will notice the change.
    #[serde(default)]
    pub(crate) visible: bool,
    /// `flight`, `parked`, `ready`, `done`, or null for a blocked or held, unclaimed ticket.
    #[serde(default)]
    pub(crate) group: Option<String>,
    #[serde(default)]
    pub(crate) repo: String,
    /// Its repository's `owner/name`; empty from a console that does not send it.
    #[serde(default)]
    pub(crate) repo_full: String,
    /// What it is doing or waits on, in a few words.
    #[serde(default)]
    pub(crate) position: String,
    #[serde(default)]
    pub(crate) labels: Vec<String>,
    #[serde(default)]
    pub(crate) milestone: Option<String>,
    #[serde(default)]
    pub(crate) milestone_rank: Option<i64>,
    /// `urgent`, `normal` or `low`.
    #[serde(default)]
    pub(crate) priority_effective: Option<String>,
    /// `ready`, `running`, `parked`, `blocked`, `held` or `done`.
    #[serde(default)]
    pub(crate) state: Option<String>,
    /// `task` or `bug`.
    #[serde(default)]
    pub(crate) kind: Option<String>,
    /// The open pull request's number.
    #[serde(default)]
    pub(crate) pr: Option<u64>,
    #[serde(default)]
    pub(crate) hold_until: Option<i64>,
    /// The open tickets it waits on, as `t-<n>`.
    #[serde(default)]
    pub(crate) blocked_by: Vec<String>,
    /// The time of its latest event, in ms.
    #[serde(default)]
    pub(crate) updated_at: Option<i64>,
    /// When it was filed, in ms.
    #[serde(default)]
    pub(crate) created_at: Option<i64>,
    /// The host of a running ticket's newest run.
    #[serde(default)]
    pub(crate) host: Option<String>,
    #[serde(default)]
    pub(crate) park: Option<Park>,
    #[serde(default)]
    pub(crate) priority: Option<String>,
    #[serde(default)]
    pub(crate) priority_by: Option<String>,
    #[serde(default)]
    pub(crate) priority_why: Option<String>,
    #[serde(default)]
    pub(crate) priority_from: Option<String>,
    #[serde(default)]
    pub(crate) fixes_main: bool,
    #[serde(default)]
    pub(crate) fixes_main_by: Option<String>,
    #[serde(default)]
    pub(crate) fixes_main_why: Option<String>,
}

/// A parked ticket's open park.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Park {
    pub(crate) taker: String,
    #[serde(default)]
    pub(crate) reason: String,
    #[serde(default)]
    pub(crate) cause: String,
    pub(crate) since: i64,
}

impl Ticket {
    /// Holds a live claim and is not parked: the tickets `stop-lane` takes, whether a job runs
    /// or the ticket waits on CI (console-api.md, `POST /api/actions/stop-lane`).
    pub(crate) fn in_flight(&self) -> bool {
        self.group.as_deref() == Some("flight")
    }

    /// Its number, the `<n>` of `t-<n>`; 0 for an id of another shape.
    pub(crate) fn number(&self) -> u64 {
        self.id
            .strip_prefix("t-")
            .and_then(|n| n.parse().ok())
            .unwrap_or(0)
    }

    /// Its state: the field, else read from the group as an older console gives it.
    pub(crate) fn state(&self) -> &str {
        match (self.state.as_deref(), self.group.as_deref()) {
            (Some(s), _) => s,
            (None, Some("flight")) => "running",
            (None, Some(g)) => g,
            (None, None) if self.hold_until.is_some() => "held",
            (None, None) => "blocked",
        }
    }

    pub(crate) fn urgent(&self) -> bool {
        self.priority_effective.as_deref() == Some("urgent")
    }

    /// Why it is urgent, first that applies: its own level, its fix-for-main mark, or the ticket
    /// whose level it inherits (console-api.md, the priority rule).
    pub(crate) fn urgent_why(&self) -> String {
        let by = |who: &Option<String>, why: &Option<String>| match (who, why) {
            (Some(b), Some(w)) => format!("{b}: {w}"),
            (Some(b), None) => b.clone(),
            (None, Some(w)) => w.clone(),
            (None, None) => String::new(),
        };
        if self.priority.as_deref() == Some("urgent") {
            let said = by(&self.priority_by, &self.priority_why);
            return if said.is_empty() {
                "urgent".into()
            } else {
                format!("urgent, set by {said}")
            };
        }
        if self.fixes_main {
            let said = by(&self.fixes_main_by, &self.fixes_main_why);
            return format!(
                "urgent, marked as the fix for main{}",
                if said.is_empty() {
                    String::new()
                } else {
                    format!(" by {said}")
                }
            );
        }
        match &self.priority_from {
            Some(from) => format!("urgent, as {from} is"),
            None => "urgent".into(),
        }
    }

    pub(crate) fn bug(&self) -> bool {
        self.kind.as_deref() == Some("bug")
    }
}
