//! The GitHub call log: one row per request the GitHub adapter sends.

use rusqlite::params;

use super::{Store, StoreError};
use crate::values::ids::{TicketId, Timestamp};

/// One request to the GitHub API. The store stamps the time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GithubCall {
    /// Which GitHub App the request was made as, or for.
    pub app: String,
    pub method: String,
    /// The route template, such as `/repos/{owner}/{repo}/pulls`.
    pub route: String,
    /// The HTTP status, or `None` when no answer came back, or on a `gh`
    /// row, whose trace gives none.
    pub status: Option<u16>,
    /// The rate limit left after the call, when GitHub said.
    pub remaining: Option<i64>,
    /// Limit, reset in Unix seconds, resource, and authentication kind.
    pub rate_limit: Option<i64>,
    pub rate_reset: Option<i64>,
    pub rate_resource: Option<String>,
    pub installation_token: Option<bool>,
    /// The ticket the call was made for; `None` for a call made for none.
    pub ticket: Option<TicketId>,
    /// Who the call was made for: the caller of `yard gh-token`. `None` for
    /// a call the conductor made.
    pub actor: Option<String>,
    /// How a `yard gh-token` request ended, on the one row it writes:
    /// `granted`, `refused`, `unconfigured` or `github_error`. `None` on a
    /// row for one HTTP request.
    pub outcome: Option<String>,
    /// The part of yard that made the request, when named.
    pub caller: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct GithubAllowance {
    pub app: String,
    /// The owner account the allowance belongs to.
    pub account: String,
    pub remaining: i64,
    pub limit: i64,
    /// Unix seconds, as GitHub reports it.
    pub reset: i64,
    pub window: i64,
}

/// The allowance one reset window spent with no row in the call log.
#[derive(Debug, Clone, serde::Serialize)]
pub struct GithubGap {
    pub app: String,
    /// The owner account the window belongs to.
    pub account: String,
    /// Unix seconds, as GitHub reports it.
    pub reset: i64,
    pub unrecorded: i64,
}

/// Counts for one caller or ticket over all routes in the last hour.
#[derive(Debug, Clone, serde::Serialize)]
pub struct GithubUsageCount {
    pub name: Option<String>,
    pub charged: i64,
    pub unchanged: i64,
    pub unanswered: i64,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct GithubRouteCount {
    pub app: String,
    /// The owner of the repository for which the call was made, if known.
    pub account: Option<String>,
    pub method: String,
    pub route: String,
    pub count: i64,
    pub caller: Option<String>,
}

impl GithubRouteCount {
    /// The route as a count line names it, with the caller when one is kept.
    pub fn name(&self) -> String {
        match &self.caller {
            Some(caller) => format!("{} {} by {caller}", self.method, self.route),
            None => format!("{} {}", self.method, self.route),
        }
    }
}

impl Store {
    /// Current installation core allowances, one per App and owner account;
    /// expired observations are not current. A window lasts an hour, so an
    /// answer older than that is never current and is not read. A row with no
    /// account counts for none.
    pub fn github_allowances(&self) -> Result<Vec<GithubAllowance>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT g.app, g.account, g.remaining, g.rate_limit, g.rate_reset,
             (SELECT h.rate_reset FROM github_calls h WHERE h.app = g.app
              AND h.account = g.account
              AND h.rate_resource = 'core' AND h.installation_token = 1
              AND h.rate_reset BETWEEN g.rate_reset - 600 AND g.rate_reset + 600
              ORDER BY h.id LIMIT 1)
             FROM (SELECT MAX(id) AS id FROM github_calls INDEXED BY github_calls_at
              WHERE at >= ?1 AND account IS NOT NULL
              AND rate_resource = 'core' AND installation_token = 1
              AND remaining IS NOT NULL AND rate_limit IS NOT NULL
              AND rate_reset IS NOT NULL GROUP BY app, account) newest
             JOIN github_calls g ON g.id = newest.id
             WHERE g.rate_reset > ?2 ORDER BY g.app, g.account",
        )?;
        let now = self.now().0;
        let rows = statement.query_map([now - 3_600_000, now / 1000], |row| {
            Ok(GithubAllowance {
                app: row.get(0)?,
                account: row.get(1)?,
                remaining: row.get(2)?,
                limit: row.get(3)?,
                reset: row.get(4)?,
                window: row.get(5)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Per App, owner account and core reset window that ended less than an
    /// hour ago or is still open: the fall from the highest to the lowest
    /// `remaining` in its rows, less the charged rows after the highest. A row
    /// with no figure (no answer, or no rate headers) counts against the
    /// account's windows whose first and last rows it falls between, as it may
    /// have been charged. Windows are never merged, so two counters never mix.
    /// A row with no account counts for none.
    pub fn github_gaps(&self) -> Result<Vec<GithubGap>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT app, account, rate_reset, MAX(0, fall - (SELECT COUNT(*) FROM github_calls u
              WHERE u.app = w.app AND u.account = w.account
              AND u.installation_token = 1 AND u.method != 'gh-token'
              AND (u.remaining IS NULL OR u.rate_reset IS NULL)
              AND (u.status IS NULL OR u.status != 304)
              AND (u.rate_resource IS NULL OR u.rate_resource = 'core')
              AND u.route NOT IN ('/graphql', '/rate_limit') AND u.route NOT LIKE '/search%'
              AND u.at BETWEEN w.first AND w.last))
             FROM (SELECT app, account, rate_limit, rate_reset, MIN(at) AS first, MAX(at) AS last,
              MAX(remaining) - MIN(remaining)
              - (SUM(status != 304) - MAX(status != 304 AND remaining = top)) AS fall
             FROM (SELECT app, account, rate_limit, rate_reset, remaining, status, at,
              MAX(remaining) OVER (PARTITION BY app, account, rate_limit, rate_reset) AS top
              FROM github_calls WHERE at >= ?1 AND rate_reset > ?2 AND account IS NOT NULL
              AND rate_resource = 'core' AND installation_token = 1
              AND remaining IS NOT NULL AND status IS NOT NULL)
             GROUP BY app, account, rate_limit, rate_reset) w
             ORDER BY app, account, rate_reset",
        )?;
        let now = self.now().0;
        let rows = statement.query_map([now - 7_200_000, now / 1000 - 3600], |row| {
            Ok(GithubGap {
                app: row.get(0)?,
                account: row.get(1)?,
                reset: row.get(2)?,
                unrecorded: row.get(3)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Last-hour request counts across all routes; unanswered calls are not
    /// assumed to have spent an allowance. A `gh` row has no status: it
    /// counts as charged, unless it read `/rate_limit`.
    pub fn github_usage_counts(
        &self,
        by_ticket: bool,
    ) -> Result<Vec<GithubUsageCount>, StoreError> {
        let group = if by_ticket {
            "CAST(ticket AS TEXT)"
        } else {
            "caller"
        };
        let sql = format!(
            "SELECT {group}, SUM(CASE WHEN method = 'gh' THEN route != '/rate_limit'
             ELSE status IS NOT NULL AND status != 304 END),
            COALESCE(SUM(status = 304), 0), SUM(status IS NULL AND method != 'gh')
            FROM github_calls
            WHERE at >= ?1 AND method != 'gh-token' GROUP BY {group}
            ORDER BY 2 DESC, 3 DESC, 1"
        );
        let mut statement = self.conn.prepare(&sql)?;
        let rows = statement.query_map([self.now().0 - 3_600_000], |row| {
            Ok(GithubUsageCount {
                name: row.get(0)?,
                charged: row.get(1)?,
                unchanged: row.get(2)?,
                unanswered: row.get(3)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Requests in the last hour, including retries but not token handouts.
    pub fn github_route_counts(&self) -> Result<Vec<GithubRouteCount>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT app, method, route, COUNT(*) AS calls, caller, account FROM github_calls
             WHERE at >= ?1 AND method != 'gh-token'
             GROUP BY app, account, method, route, caller
             ORDER BY calls DESC, app, account, method, route, caller",
        )?;
        let rows = statement.query_map([self.now().0 - 3_600_000], |row| {
            Ok(GithubRouteCount {
                app: row.get(0)?,
                method: row.get(1)?,
                route: row.get(2)?,
                count: row.get(3)?,
                caller: row.get(4)?,
                account: row.get(5)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn record_github_call(&self, call: &GithubCall) -> Result<(), StoreError> {
        self.record_github_call_for_account(call, None)
    }

    /// Record a call for the owner account of its repository, when known.
    pub fn record_github_call_for_account(
        &self,
        call: &GithubCall,
        account: Option<&str>,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO github_calls (at, app, method, route, status, remaining, ticket, actor, outcome, rate_limit, rate_reset, rate_resource, installation_token, caller, account)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
            params![
                self.now().0,
                call.app,
                call.method,
                call.route,
                call.status,
                call.remaining,
                call.ticket.map(|ticket| ticket.0),
                call.actor,
                call.outcome,
                call.rate_limit,
                call.rate_reset,
                call.rate_resource,
                call.installation_token,
                call.caller,
                account,
            ],
        )?;
        Ok(())
    }

    /// The GitHub API budget left for each App, as of the last call that
    /// reported one: `(app, remaining, when)`, by App name.
    pub fn github_budgets(&self) -> Result<Vec<(String, i64, Timestamp)>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT g.app, g.remaining, g.at FROM github_calls g
             JOIN (SELECT MAX(id) AS id FROM github_calls
                   WHERE remaining IS NOT NULL GROUP BY app) l ON l.id = g.id
             ORDER BY g.app",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((row.get(0)?, row.get(1)?, Timestamp(row.get(2)?)))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Delete the calls logged before `before`, keeping each App's last call
    /// that reported a budget, which [`Store::github_budgets`] reads. Returns
    /// how many rows went.
    pub fn prune_github_calls(&self, before: Timestamp) -> Result<usize, StoreError> {
        Ok(self.conn.execute(
            "DELETE FROM github_calls WHERE at < ?1
             AND id NOT IN (SELECT MAX(id) FROM github_calls
                            WHERE remaining IS NOT NULL GROUP BY app)",
            [before.0],
        )?)
    }

    /// Every call logged from `since` on, oldest first.
    pub fn github_calls(
        &self,
        since: Timestamp,
    ) -> Result<Vec<(Timestamp, GithubCall)>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT at, app, method, route, status, remaining, ticket, actor, outcome, rate_limit, rate_reset, rate_resource, installation_token, caller FROM github_calls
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
                    rate_limit: row.get(9)?,
                    rate_reset: row.get(10)?,
                    rate_resource: row.get(11)?,
                    installation_token: row.get(12)?,
                    caller: row.get(13)?,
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
    use crate::store::testing::store;
    use crate::values::clock::Clock;

    fn call(route: &str, status: Option<u16>) -> GithubCall {
        GithubCall {
            app: "agents".to_string(),
            method: "GET".to_string(),
            route: route.to_string(),
            status,
            remaining: status.map(|_| 4_999),
            rate_limit: None,
            rate_reset: None,
            rate_resource: None,
            installation_token: None,
            ticket: None,
            actor: None,
            outcome: None,
            caller: None,
        }
    }

    #[test]
    fn calls_can_keep_their_account_without_changing_legacy_rows() {
        let (store, _) = crate::store::testing::store();
        let request = call("/a", Some(200));
        store.record_github_call(&request).unwrap();
        store
            .record_github_call_for_account(&request, Some("first"))
            .unwrap();
        store
            .record_github_call_for_account(&request, Some("second"))
            .unwrap();
        let mut statement = store
            .conn
            .prepare("SELECT account FROM github_calls ORDER BY id")
            .unwrap();
        let accounts: Vec<Option<String>> = statement
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(
            accounts,
            [None, Some("first".into()), Some("second".into())]
        );
    }

    #[test]
    fn account_migration_preserves_old_calls_without_guessing_their_owner() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE github_calls (id INTEGER PRIMARY KEY, app TEXT, remaining INTEGER);
             INSERT INTO github_calls VALUES (1, 'agents', 42);",
        )
        .unwrap();
        conn.execute_batch(include_str!(
            "testdata/squashed/202612312232_github_call_account.sql"
        ))
        .unwrap();
        let row: (String, i64, Option<String>) = conn
            .query_row(
                "SELECT app, remaining, account FROM github_calls",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(row, ("agents".into(), 42, None));
    }

    #[test]
    fn usage_reads_cost_no_more_with_old_history() {
        fn work(old: usize) -> (usize, usize) {
            let (mut store, clock) = store();
            let mut answer = call("/old", Some(200));
            answer.rate_limit = Some(5000);
            answer.rate_reset = Some(1000);
            answer.rate_resource = Some("core".into());
            answer.installation_token = Some(true);
            for _ in 0..old {
                store
                    .record_github_call_for_account(&answer, Some("first"))
                    .unwrap();
            }
            clock.advance(Duration::from_secs(4000));
            answer.rate_reset = Some(8000);
            for _ in 0..100 {
                store
                    .record_github_call_for_account(&answer, Some("first"))
                    .unwrap();
            }
            let measured = crate::store::testing::count_work(&mut store);
            assert_eq!(store.github_allowances().unwrap().len(), 1);
            assert_eq!(store.github_route_counts().unwrap()[0].count, 100);
            measured.taken()
        }
        let (small_queries, small_steps) = work(1000);
        let (big_queries, big_steps) = work(10000);
        assert_eq!(small_queries, big_queries);
        assert!(
            big_steps * 5 <= small_steps.max(1) * 6,
            "SQL steps: {small_steps}k vs {big_steps}k"
        );
    }

    #[test]
    fn usage_counts_exclude_old_calls_and_handouts_and_order_groups() {
        let (store, clock) = store();
        let mut old = call("/old", Some(200));
        old.caller = Some("old".into());
        old.ticket = Some(TicketId(99));
        store.record_github_call(&old).unwrap();
        clock.advance(Duration::from_secs(1));
        let mut boundary = call("/boundary", Some(304));
        boundary.caller = Some("beta".into());
        boundary.ticket = Some(TicketId(2));
        store.record_github_call(&boundary).unwrap();
        clock.advance(Duration::from_secs(3600));
        for (caller, ticket, status) in [
            ("beta", 2, Some(200)),
            ("alpha", 1, Some(200)),
            ("alpha", 1, Some(200)),
            ("gamma", 3, Some(200)),
            ("gamma", 3, Some(304)),
            ("aardvark", 4, Some(200)),
        ] {
            let mut request = call("/new", status);
            request.caller = Some(caller.into());
            request.ticket = Some(TicketId(ticket));
            store.record_github_call(&request).unwrap();
        }
        let mut handout = call("/token", Some(200));
        handout.method = "gh-token".into();
        handout.caller = Some("handout".into());
        handout.ticket = Some(TicketId(88));
        store.record_github_call(&handout).unwrap();
        assert_eq!(
            serde_json::to_value(store.github_usage_counts(false).unwrap()).unwrap(),
            serde_json::json!([
                {"name":"alpha", "charged":2, "unchanged":0, "unanswered":0},
                {"name":"beta", "charged":1, "unchanged":1, "unanswered":0},
                {"name":"gamma", "charged":1, "unchanged":1, "unanswered":0},
                {"name":"aardvark", "charged":1, "unchanged":0, "unanswered":0}
            ])
        );
        assert_eq!(
            serde_json::to_value(store.github_usage_counts(true).unwrap()).unwrap(),
            serde_json::json!([
                {"name":"1", "charged":2, "unchanged":0, "unanswered":0},
                {"name":"2", "charged":1, "unchanged":1, "unanswered":0},
                {"name":"3", "charged":1, "unchanged":1, "unanswered":0},
                {"name":"4", "charged":1, "unchanged":0, "unanswered":0}
            ])
        );
    }

    #[test]
    fn route_counts_are_sql_grouped_ordered_and_only_last_hour_requests() {
        let (store, clock) = store();
        store.record_github_call(&call("/old", Some(200))).unwrap();
        clock.advance(Duration::from_secs(3601));
        for route in ["/b", "/a", "/a", "/c", "/a", "/b"] {
            store.record_github_call(&call(route, Some(200))).unwrap();
        }
        let mut handout = call("/token", None);
        handout.method = "gh-token".into();
        store.record_github_call(&handout).unwrap();
        let counts = store.github_route_counts().unwrap();
        assert_eq!(
            counts
                .iter()
                .map(|r| (r.route.as_str(), r.count))
                .collect::<Vec<_>>(),
            [("/a", 3), ("/b", 2), ("/c", 1)]
        );
        // Calls of one route count apart for each caller.
        for caller in ["x", "y", "y"] {
            let mut read = call("/d", Some(200));
            read.caller = Some(caller.into());
            store.record_github_call(&read).unwrap();
        }
        let counts = store.github_route_counts().unwrap();
        let named: Vec<_> = counts
            .iter()
            .filter(|r| r.route == "/d")
            .map(|r| (r.name(), r.count))
            .collect();
        assert_eq!(
            named,
            [("GET /d by y".into(), 2), ("GET /d by x".into(), 1)]
        );
    }

    #[test]
    fn only_installation_core_answers_change_current_allowance() {
        let (store, clock) = store();
        let mut answer = call("/a", Some(200));
        answer.rate_limit = Some(5000);
        answer.rate_reset = Some(3600);
        answer.rate_resource = Some("core".into());
        answer.installation_token = Some(true);
        store
            .record_github_call_for_account(&answer, Some("first"))
            .unwrap();
        answer.remaining = Some(1);
        answer.rate_resource = Some("graphql".into());
        store
            .record_github_call_for_account(&answer, Some("first"))
            .unwrap();
        answer.rate_resource = Some("core".into());
        answer.installation_token = Some(false);
        store
            .record_github_call_for_account(&answer, Some("first"))
            .unwrap();
        store
            .record_github_call_for_account(&call("/legacy", Some(200)), Some("first"))
            .unwrap();
        // A complete row from before accounts were kept.
        answer.installation_token = Some(true);
        store.record_github_call(&answer).unwrap();
        let allowances = store.github_allowances().unwrap();
        assert_eq!(allowances.len(), 1);
        assert_eq!(allowances[0].remaining, 4999);
        clock.advance(Duration::from_secs(3599));
        assert!(store.github_allowances().unwrap().is_empty());
    }

    #[test]
    fn a_gap_is_the_fall_no_row_accounts_for_within_one_window() {
        let (store, clock) = store();
        // Window 3600: 100 down to 94 with three charged rows after the
        // first, one 304 and one that got no answer, so 2 are nobody's.
        // Window 3601 has none.
        for (reset, remaining, status) in [
            (3600, 100, 200),
            (3601, 50, 200),
            (3600, 99, 200),
            (3600, 99, 304),
            (3600, 95, 200),
            (3601, 49, 200),
            (3600, 94, 200),
        ] {
            let mut row = call("/a", Some(status));
            row.remaining = Some(remaining);
            row.rate_reset = Some(reset);
            row.rate_resource = Some("core".into());
            row.installation_token = Some(true);
            store
                .record_github_call_for_account(&row, Some("first"))
                .unwrap();
        }
        // After window 3601's last row, so it lowers only window 3600.
        clock.advance(Duration::from_secs(1));
        let mut timed_out = call("/a", None);
        timed_out.remaining = None;
        timed_out.installation_token = Some(true);
        store
            .record_github_call_for_account(&timed_out, Some("first"))
            .unwrap();
        let mut last = call("/a", Some(304));
        last.remaining = Some(94);
        last.rate_reset = Some(3600);
        last.rate_resource = Some("core".into());
        last.installation_token = Some(true);
        store
            .record_github_call_for_account(&last, Some("first"))
            .unwrap();
        let gaps = store.github_gaps().unwrap();
        let found: Vec<_> = gaps.iter().map(|g| (g.reset, g.unrecorded)).collect();
        assert_eq!(found, [(3600, 2), (3601, 0)]);
    }

    #[test]
    fn accounts_that_reset_at_the_same_second_do_not_mix_in_gaps() {
        let (store, clock) = store();
        let record = |account: Option<&str>, remaining: Option<i64>| {
            let mut row = call("/a", remaining.map(|_| 200));
            row.remaining = remaining;
            row.rate_limit = remaining.map(|_| 5000);
            row.rate_reset = remaining.map(|_| 3600);
            row.rate_resource = Some("core".into());
            row.installation_token = Some(true);
            store.record_github_call_for_account(&row, account).unwrap();
            clock.advance(Duration::from_secs(1));
        };
        // `first` falls by 5 with one row after its highest: 4 are nobody's.
        // `second` falls by 3 with one row and one unanswered call: 1 is.
        // The rows with no account would widen and lower both.
        record(None, Some(4000));
        record(Some("first"), Some(100));
        record(Some("second"), Some(4900));
        record(Some("second"), None);
        record(None, None);
        record(Some("first"), Some(95));
        record(Some("second"), Some(4897));
        record(None, Some(1));
        let gaps = store.github_gaps().unwrap();
        let found: Vec<_> = gaps
            .iter()
            .map(|g| (g.account.as_str(), g.reset, g.unrecorded))
            .collect();
        assert_eq!(found, [("first", 3600, 4), ("second", 3600, 1)]);
    }

    #[test]
    fn call_log_keeps_the_rate_limit_headers() {
        let (store, _) = store();
        store.record_github_call(&call("/a", Some(200))).unwrap();
        let headers: (Option<i64>, Option<i64>, Option<String>) = store
            .conn
            .query_row(
                "SELECT rate_limit, rate_reset, rate_resource FROM github_calls LIMIT 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(headers, (None, None, None));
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
    fn the_budget_of_each_app_is_its_last_call_that_reported_one() {
        let (store, clock) = store();
        assert!(store.github_budgets().unwrap().is_empty());
        let budget = |app: &str, remaining: Option<i64>| GithubCall {
            app: app.to_string(),
            remaining,
            ..call("/a", Some(200))
        };
        store
            .record_github_call(&budget("agents", Some(4_000)))
            .unwrap();
        store
            .record_github_call(&budget("switchyard", Some(900)))
            .unwrap();
        clock.advance(Duration::from_secs(1));
        let later = clock.now();
        store
            .record_github_call(&budget("agents", Some(3_999)))
            .unwrap();
        // A call GitHub did not answer leaves the last budget standing.
        store.record_github_call(&budget("agents", None)).unwrap();
        assert_eq!(
            store.github_budgets().unwrap(),
            [
                ("agents".to_string(), 3_999, later),
                ("switchyard".to_string(), 900, Timestamp(1_000)),
            ]
        );
    }

    #[test]
    fn calls_before_a_time_go_and_each_apps_last_budget_stays() {
        let (store, clock) = store();
        let of = |app: &str, route: &str, remaining| GithubCall {
            app: app.to_string(),
            remaining,
            ..call(route, Some(200))
        };
        store
            .record_github_call(&of("agents", "/old", Some(10)))
            .unwrap();
        store
            .record_github_call(&of("agents", "/last", Some(9)))
            .unwrap();
        store
            .record_github_call(&of("agents", "/none", None))
            .unwrap();
        clock.advance(Duration::from_secs(10));
        let cut = clock.now();
        store
            .record_github_call(&of("agents", "/new", None))
            .unwrap();
        // `/old` and `/none` go; `/last` is the budget read, `/new` is new.
        assert_eq!(store.prune_github_calls(cut).unwrap(), 2);
        let routes: Vec<_> = store
            .github_calls(Timestamp(0))
            .unwrap()
            .into_iter()
            .map(|(_, call)| call.route)
            .collect();
        assert_eq!(routes, ["/last", "/new"]);
        assert_eq!(store.github_budgets().unwrap()[0].1, 9);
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
