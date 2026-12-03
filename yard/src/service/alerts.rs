//! Alerts: what `yardd` tells a role without being asked. Each is an
//! `alert` post from `yardd` to `[service] alerts_to` (default `flywheel`):
//! a park, a round alert, a spend stop, a main turning red or green, and
//! the first failed backup of a run of failures. A post that cannot be
//! written is logged; it never stops what raised it.
//!
//! Parks, spend stops and main changes are owed by the record: each tick
//! posts the alert for each one that has none since it was recorded, so an
//! alert a crash or a failed post lost is posted on a later tick, once.
//!
//! Also the stopped tickets `yard status` lists.

use serde::Serialize;
use serde_json::Value;

use crate::conductor::{ParkReport, Report};
use crate::config::Config;
use crate::dispatcher::{RELEASES, SPEND_FACTOR, STOPS};
use crate::store::{NewPost, PostKind, Store, StoreError, TicketState, YARDD};
use crate::types::{TicketId, Timestamp};

/// Post one alert, about `ticket` when given.
pub fn alert(store: &Store, config: &Config, ticket: Option<TicketId>, body: &str) {
    let post = NewPost {
        sender: YARDD.to_string(),
        addressee: Some(config.service.alerts_to.clone()),
        kind: PostKind::Alert,
        ticket,
        reply_to: None,
        body: body.to_string(),
    };
    if let Err(error) = store.new_post(&post) {
        eprintln!(
            "yardd: posting an alert to {}: {error}",
            config.service.alerts_to
        );
    }
}

/// Post each round alert in a pass's report.
pub fn round_alerts(store: &Store, config: &Config, id: TicketId, report: &Report) {
    for round in &report.alerts {
        alert(
            store,
            config,
            Some(id),
            &format!("{id} started round {round}"),
        );
    }
}

/// Post the alert each stopped ticket is owed: one per stop, unless one
/// was posted since the stop was recorded.
pub fn alert_stops(store: &Store, config: &Config) -> Result<(), StoreError> {
    for stop in stopped(store)? {
        let id = stop.ticket;
        let (prefix, text) = match stop.step {
            Some(_) => {
                let text = match serde_json::from_value::<ParkReport>(stop.payload) {
                    Ok(park) => park_text(id, &park),
                    Err(_) => format!("{id} parked: {}", stop.reason),
                };
                (format!("{id} parked"), text)
            }
            None => {
                let prefix = format!("{id} stopped by the spend brake");
                let text = format!(
                    "{prefix} at {} tokens, past {SPEND_FACTOR} times the median {}: \
                     yard unpark lets it run",
                    stop.payload["tokens"], stop.payload["median_tokens"]
                );
                (prefix, text)
            }
        };
        if !store.alerted_since(Some(id), &prefix, stop.at)? {
            alert(store, config, Some(id), &text);
        }
    }
    Ok(())
}

/// Post the alert `repo`'s latest recorded main change is owed, unless one
/// was posted since the change was recorded.
pub fn alert_main(store: &Store, config: &Config, repo: &str) -> Result<(), StoreError> {
    let Some(change) = store.main_state(repo)? else {
        return Ok(());
    };
    let prefix = format!("main of {repo} is ");
    if store.alerted_since(None, &prefix, change.at)? {
        return Ok(());
    }
    let text = match change.red {
        true => format!("{prefix}red: nothing new launches there and its merges wait"),
        false => format!("{prefix}green again"),
    };
    alert(store, config, None, &text);
    Ok(())
}

/// `t-1 parked at build: job_failed`, then what the conductor saw and the
/// logs, one per line.
pub fn park_text(id: TicketId, park: &ParkReport) -> String {
    let mut text = format!("{id} parked at {}: {}", park.step, word(&park.reason));
    if !park.seen.is_empty() {
        text += &format!("\n{}", park.seen);
    }
    if !park.logs.is_empty() {
        text += &format!("\nlogs: {}", park.logs.join(", "));
    }
    text
}

/// A ticket a park or a spend stop holds: no unpark or close request
/// follows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Stopped {
    pub ticket: TicketId,
    /// The park's reason, or `spend` for a spend stop.
    pub reason: String,
    /// The step the park names; none for a spend stop.
    pub step: Option<String>,
    /// When the stop was recorded.
    pub at: Timestamp,
    /// The stop's payload.
    #[serde(skip)]
    pub payload: Value,
}

/// Every open ticket a park or a spend stop holds, oldest stop first.
pub fn stopped(store: &Store) -> Result<Vec<Stopped>, StoreError> {
    let mut stopped = Vec::new();
    for ticket in store.list_tickets()? {
        if ticket.state != TicketState::Open {
            continue;
        }
        let events = store.events(ticket.id)?;
        let Some(at) = events
            .iter()
            .rposition(|event| STOPS.contains(&event.name.as_str()))
        else {
            continue;
        };
        if events[at + 1..]
            .iter()
            .any(|event| RELEASES.contains(&event.name.as_str()))
        {
            continue;
        }
        let stop = &events[at];
        let field = |name: &str| stop.payload[name].as_str().map(str::to_string);
        let (reason, step) = match stop.name.as_str() {
            "parked" => (field("reason").unwrap_or_default(), field("step")),
            _ => ("spend".to_string(), None),
        };
        stopped.push(Stopped {
            ticket: ticket.id,
            reason,
            step,
            at: stop.at,
            payload: stop.payload.clone(),
        });
    }
    stopped.sort_by_key(|stop| stop.at);
    Ok(stopped)
}

/// A whole-unit age: `45s`, `12m`, `5h`, `3d`.
pub fn age(since: Timestamp, now: Timestamp) -> String {
    let secs = (now.0 - since.0).max(0) / 1000;
    match secs {
        ..60 => format!("{secs}s"),
        60..3_600 => format!("{}m", secs / 60),
        3_600..86_400 => format!("{}h", secs / 3_600),
        _ => format!("{}d", secs / 86_400),
    }
}

fn word<T: Serialize>(value: &T) -> String {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(word)) => word,
        Ok(other) => other.to_string(),
        Err(error) => error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conductor::{Outcome, Step, Wait};
    use crate::store::testing::{store, ticket};

    #[test]
    fn each_round_alert_in_a_report_is_posted() {
        let (store, _) = store();
        let id = ticket(&store, "a", &[]).id;
        let config = crate::config::Config::parse(
            &crate::config::testing::text("yard.db"),
            std::path::Path::new("."),
        )
        .unwrap();
        let report = Report {
            outcome: Outcome::Wait {
                step: Step::WaitCi,
                on: Wait::RateLimited(std::time::Duration::from_secs(1)),
            },
            alerts: vec![4, 5],
        };
        round_alerts(&store, &config, id, &report);
        let posts = store.posts_since(Timestamp(0)).unwrap();
        let bodies: Vec<&str> = posts.iter().map(|post| post.body.as_str()).collect();
        assert_eq!(bodies, ["t-1 started round 4", "t-1 started round 5"]);
        assert!(posts.iter().all(|post| post.kind == PostKind::Alert
            && post.addressee == "flywheel"
            && post.ticket == Some(id)));
    }

    #[test]
    fn an_age_is_counted_in_its_largest_whole_unit() {
        let at = |secs: i64| Timestamp(secs * 1000);
        assert_eq!(age(at(0), at(59)), "59s");
        assert_eq!(age(at(0), at(60)), "1m");
        assert_eq!(age(at(0), at(3_599)), "59m");
        assert_eq!(age(at(0), at(7_200)), "2h");
        assert_eq!(age(at(0), at(3 * 86_400)), "3d");
        assert_eq!(age(at(10), at(0)), "0s");
    }
}
