//! The GitHub call log: one row per request the GitHub adapter sends.

use rusqlite::params;

use super::{Store, StoreError};
use crate::types::{TicketId, Timestamp};

/// One request to the GitHub API. The store stamps the time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GithubCall {
    /// Which GitHub App the request was made as, or for.
    pub app: String,
    pub method: String,
    /// The route template, such as `/repos/{owner}/{repo}/pulls`.
    pub route: String,
    /// The HTTP status, or `None` when no answer came back.
    pub status: Option<u16>,
    /// The rate limit left after the call, when GitHub said.
    pub remaining: Option<i64>,
    /// The ticket the call was made for; `None` for a call made for none.
    pub ticket: Option<TicketId>,
    /// Who the call was made for: the caller of `yard gh-token`. `None` for
    /// a call the conductor made.
    pub actor: Option<String>,
    /// How a `yard gh-token` request ended, on the one row it writes:
    /// `granted`, `refused`, `unconfigured` or `github_error`. `None` on a
    /// row for one HTTP request.
    pub outcome: Option<String>,
}

impl Store {
    pub fn record_github_call(&self, call: &GithubCall) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO github_calls (at, app, method, route, status, remaining, ticket, actor, outcome)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                self.now().0,
                call.app,
                call.method,
                call.route,
                call.status,
                call.remaining,
                call.ticket.map(|ticket| ticket.0),
                call.actor,
                call.outcome
            ],
        )?;
        Ok(())
    }

    /// Every call logged from `since` on, oldest first.
    pub fn github_calls(
        &self,
        since: Timestamp,
    ) -> Result<Vec<(Timestamp, GithubCall)>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT at, app, method, route, status, remaining, ticket, actor, outcome FROM github_calls
             WHERE at >= ?1 ORDER BY id",
        )?;
        let rows = statement.query_map([since.0], |row| {
            Ok((
                Timestamp(row.get(0)?),
                GithubCall {
                    app: row.get(1)?,
                    method: row.get(2)?,
                    route: row.get(3)?,
                    status: row.get(4)?,
                    remaining: row.get(5)?,
                    ticket: row.get::<_, Option<i64>>(6)?.map(TicketId),
                    actor: row.get(7)?,
                    outcome: row.get(8)?,
                },
            ))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::ports::clock::Clock;
    use crate::store::testing::store;

    fn call(route: &str, status: Option<u16>) -> GithubCall {
        GithubCall {
            app: "agents".to_string(),
            method: "GET".to_string(),
            route: route.to_string(),
            status,
            remaining: status.map(|_| 4_999),
            ticket: None,
            actor: None,
            outcome: None,
        }
    }

    #[test]
    fn calls_are_stamped_and_read_back_from_a_time_on() {
        let (store, clock) = store();
        store.record_github_call(&call("/old", Some(200))).unwrap();
        clock.advance(Duration::from_secs(1));
        let since = clock.now();
        store.record_github_call(&call("/a", Some(200))).unwrap();
        store.record_github_call(&call("/b", None)).unwrap();

        assert_eq!(
            store.github_calls(since).unwrap(),
            [(since, call("/a", Some(200))), (since, call("/b", None)),]
        );
    }

    #[test]
    fn a_call_keeps_its_ticket_and_a_call_with_none_stays_null() {
        let (store, _) = store();
        let for_ticket = GithubCall {
            ticket: Some(TicketId(7)),
            ..call("/a", Some(200))
        };
        store.record_github_call(&for_ticket).unwrap();
        store.record_github_call(&call("/b", Some(200))).unwrap();

        let calls = store.github_calls(Timestamp(0)).unwrap();
        assert_eq!(calls[0].1.ticket, Some(TicketId(7)));
        assert_eq!(calls[1].1.ticket, None);
        let nulls: i64 = store
            .conn
            .query_row(
                "SELECT count(*) FROM github_calls WHERE ticket IS NULL",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(nulls, 1);
    }
}
