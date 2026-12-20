//! One CI failure on many tickets (pipeline.md, "One failure on many
//! tickets"): the same test failing on two or more of a repo's tickets
//! within the repo's `failure_group_hours` raises one alert to the repo's
//! role, once per test per window.

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::{OptionalExtension, params};
use serde_json::json;

use super::posts::{NewPost, Post, PostKind};
use super::{Store, StoreError, TicketState};
use crate::types::{TicketId, Timestamp};

/// `{test, tickets, post, covered}`: on the newest ticket of a group, the
/// alert `post` that told the repo's role `test` failed on each of
/// `tickets` within the window; `covered` is the open ticket that covers
/// the test (its flake ticket, the one main's quarantine lists it under, or
/// the repo's fix for red main), or `null`. While one is newer than the
/// window, the test raises no other alert. The conductor reads it as no
/// event.
pub const FAILURE_GROUPED: &str = "ci.failure_grouped";

/// The fewest tickets a test must fail on to group.
const GROUP_TICKETS: usize = 2;

impl Store {
    /// Alert `repo`'s role once about each test that failed on two or more
    /// of the repo's tickets since `window_ms` ago and has had no alert in
    /// that time. A failure is a `flake.seen` (a pass on rerun included) or
    /// a test of a `wait_ci.failed`'s `new`, so one main's own red forgave
    /// does not count; a failed job whose log named no test is its
    /// `job:<workflow>/<job>` name. Returns the posts written.
    pub fn group_failures(&self, repo: &str, window_ms: i64) -> Result<Vec<Post>, StoreError> {
        let since = Timestamp(self.now().0 - window_ms);
        let mut posts = Vec::new();
        for (test, tickets) in self.failed_tests(repo, since)? {
            let Some(&newest) = tickets.iter().next_back() else {
                continue;
            };
            if tickets.len() < GROUP_TICKETS {
                continue;
            }
            let post = self.atomically(|| {
                if self.grouped_since(repo, &test, since)? {
                    return Ok(None);
                }
                self.alert_group(repo, &test, &tickets, newest, window_ms)
                    .map(Some)
            })?;
            posts.extend(post);
        }
        Ok(posts)
    }

    /// Each test that failed on a ticket of `repo` since `since`, with the
    /// tickets it failed on.
    fn failed_tests(
        &self,
        repo: &str,
        since: Timestamp,
    ) -> Result<BTreeMap<String, BTreeSet<TicketId>>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT json_extract(e.payload, '$.test'), e.ticket_id
             FROM events e JOIN tickets t ON t.id = e.ticket_id
             WHERE e.name = 'flake.seen' AND e.at >= ?1 AND t.repo = ?2
             UNION ALL
             SELECT n.value, e.ticket_id
             FROM events e JOIN tickets t ON t.id = e.ticket_id,
                  json_each(e.payload, '$.new') n
             WHERE e.name = 'wait_ci.failed' AND e.at >= ?1 AND t.repo = ?2",
        )?;
        let rows = statement
            .query_map(params![since.0, repo], |row| {
                Ok((row.get::<_, Option<String>>(0)?, TicketId(row.get(1)?)))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let mut tests: BTreeMap<String, BTreeSet<TicketId>> = BTreeMap::new();
        for (test, ticket) in rows {
            if let Some(test) = test.filter(|test| !test.is_empty()) {
                tests.entry(test).or_default().insert(ticket);
            }
        }
        Ok(tests)
    }

    /// Whether `test` of `repo` had its group's alert since `since`.
    fn grouped_since(&self, repo: &str, test: &str, since: Timestamp) -> Result<bool, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT 1 FROM events e JOIN tickets t ON t.id = e.ticket_id
                 WHERE e.name = ?1 AND e.at >= ?2 AND t.repo = ?3
                   AND json_extract(e.payload, '$.test') = ?4
                 LIMIT 1",
                params![FAILURE_GROUPED, since.0, repo, test],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }

    /// Inside the caller's transaction: post the group's alert to `repo`'s
    /// role and record it on `newest`, the newest of `tickets`.
    fn alert_group(
        &self,
        repo: &str,
        test: &str,
        tickets: &BTreeSet<TicketId>,
        newest: TicketId,
        window_ms: i64,
    ) -> Result<Post, StoreError> {
        let covered = self.covering(repo, test)?;
        let names = tickets
            .iter()
            .map(TicketId::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        let hours = window_ms / (60 * 60 * 1000);
        // One post template (console-api.md): a short headline, the test
        // and tickets on lines of their own.
        let mut body = format!(
            "One test failed on {} tickets in {hours} hours\n\n\
             Test: {test}\nTickets of {repo}: {names}\n",
            tickets.len()
        );
        body.push_str(&match &covered {
            Some((ticket, why)) => format!("{ticket} covers it: {why}."),
            None => "No open ticket covers it.".to_string(),
        });
        let role = self.repo_role(repo);
        let post = self.new_post(&NewPost {
            sender: super::YARDD.to_string(),
            addressee: Some(role),
            kind: PostKind::Alert,
            ticket: covered.as_ref().map(|(ticket, _)| *ticket),
            reply_to: None,
            body,
        })?;
        let payload = json!({
            "test": test,
            "tickets": tickets,
            "post": post.id,
            "covered": covered.map(|(ticket, _)| ticket),
        });
        self.append_event(newest, FAILURE_GROUPED, &payload)?;
        Ok(post)
    }

    /// `repo`'s `[repos.<name>] role`, else its triage role.
    pub(super) fn repo_role(&self, repo: &str) -> String {
        match self.routing.repo_roles.get(repo) {
            Some(role) => role.clone(),
            None => self.routing.repo_triage(repo).to_string(),
        }
    }

    /// The open ticket of `repo` that covers `test`, and how: its flake
    /// (or host) ticket, else the ticket main's quarantine lists it under
    /// (a `flake.sighted` naming it), else the repo's fix for red main.
    fn covering(
        &self,
        repo: &str,
        test: &str,
    ) -> Result<Option<(TicketId, &'static str)>, StoreError> {
        if let Some(ticket) = self.open_flake_ticket(test)?
            && self.ticket(ticket)?.repo == repo
        {
            return Ok(Some((ticket, "it is the test's flake ticket")));
        }
        let open = super::text(&TicketState::Open)?;
        let quarantined: Option<i64> = self
            .conn
            .query_row(
                "SELECT t.id FROM events e JOIN tickets t ON t.id = e.ticket_id
                 WHERE e.name = ?1 AND json_extract(e.payload, '$.test') = ?2
                   AND t.repo = ?3 AND t.state = ?4
                 ORDER BY e.seq DESC LIMIT 1",
                params![super::flakes::FLAKE_SIGHTED, test, repo, open],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(ticket) = quarantined {
            return Ok(Some((
                TicketId(ticket),
                "main's quarantine lists the test under it",
            )));
        }
        Ok(self
            .red_main_fix(repo)?
            .map(|ticket| (ticket, "it is the open fix for red main")))
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::store::testing::{new_ticket, store, ticket};

    const HOUR_MS: i64 = 60 * 60 * 1000;
    const REPO: &str = "example/widgets";

    /// A sighting of `test` on `ticket`.
    fn seen(store: &Store, ticket: TicketId, test: &str) {
        store
            .append_event(ticket, "flake.seen", &json!({ "test": test }))
            .unwrap();
    }

    /// A CI failure on `ticket` whose new tests are `new`.
    fn failed(store: &Store, ticket: TicketId, new: &[&str]) {
        let payload = json!({"commit": "c1", "checks": ["test"], "new": new});
        store
            .append_event(ticket, "wait_ci.failed", &payload)
            .unwrap();
    }

    fn grouped(store: &Store, ticket: TicketId) -> Vec<serde_json::Value> {
        store
            .events(ticket)
            .unwrap()
            .into_iter()
            .filter(|event| event.name == FAILURE_GROUPED)
            .map(|event| event.payload)
            .collect()
    }

    #[test]
    fn one_test_failing_on_two_tickets_alerts_the_repos_role_once_per_window() {
        let (store, clock) = store();
        let a = ticket(&store, "a", &[]).id;
        let b = ticket(&store, "b", &[]).id;
        let c = ticket(&store, "c", &[]).id;
        // One ticket alone, however often, is no group.
        seen(&store, a, "t::flaky");
        seen(&store, a, "t::flaky");
        assert!(store.group_failures(REPO, 24 * HOUR_MS).unwrap().is_empty());

        // A pass on rerun and a new CI failure on another ticket group.
        failed(&store, b, &["t::flaky", "t::other"]);
        let posts = store.group_failures(REPO, 24 * HOUR_MS).unwrap();
        assert_eq!(posts.len(), 1, "{posts:?}");
        let post = &posts[0];
        assert_eq!(post.kind, PostKind::Alert);
        assert_eq!(post.addressee, "flywheel");
        assert_eq!(
            post.body,
            format!(
                "One test failed on 2 tickets in 24 hours\n\n\
                 Test: t::flaky\nTickets of {REPO}: {a}, {b}\nNo open ticket covers it."
            )
        );
        assert_eq!(
            grouped(&store, b),
            [json!({"test": "t::flaky", "tickets": [a, b], "post": post.id, "covered": null})]
        );

        // More failures in the same window raise nothing more.
        seen(&store, c, "t::flaky");
        assert!(store.group_failures(REPO, 24 * HOUR_MS).unwrap().is_empty());

        // Past the window, the group alerts again when it fails again.
        clock.advance(Duration::from_secs(25 * 60 * 60));
        assert!(store.group_failures(REPO, 24 * HOUR_MS).unwrap().is_empty());
        seen(&store, a, "t::flaky");
        seen(&store, c, "t::flaky");
        let again = store.group_failures(REPO, 24 * HOUR_MS).unwrap();
        assert_eq!(again.len(), 1, "{again:?}");
        assert!(
            again[0].body.contains(&format!(": {a}, {c}\n")),
            "{}",
            again[0].body
        );
    }

    #[test]
    fn a_group_is_per_repo_and_ignores_forgiven_failures() {
        let (store, _clock) = store();
        let a = ticket(&store, "a", &[]).id;
        let mut other = new_ticket("b", &[]);
        other.repo = "example/other".to_string();
        let b = store.new_ticket(&other).unwrap().id;
        let c = ticket(&store, "c", &[]).id;
        seen(&store, a, "job:ci/test");
        seen(&store, b, "job:ci/test");
        // A failure main's red forgave is in `checks` only, not `new`.
        failed(&store, c, &[]);
        assert!(store.group_failures(REPO, 24 * HOUR_MS).unwrap().is_empty());
        seen(&store, c, "job:ci/test");
        let posts = store.group_failures(REPO, 24 * HOUR_MS).unwrap();
        assert_eq!(posts.len(), 1);
        assert!(posts[0].body.contains("\nTest: job:ci/test\n"));
        assert!(
            store
                .group_failures("example/other", 24 * HOUR_MS)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn the_alert_names_the_open_flake_ticket_that_covers_the_test() {
        let (store, _clock) = store();
        let a = ticket(&store, "a", &[]).id;
        let b = ticket(&store, "b", &[]).id;
        let flake = ticket(&store, "Flaky test: t::flaky", &[]).id;
        seen(&store, a, "t::flaky");
        seen(&store, b, "t::flaky");
        let posts = store.group_failures(REPO, 24 * HOUR_MS).unwrap();
        assert_eq!(posts.len(), 1);
        assert!(
            posts[0].body.ends_with(&format!(
                "{flake} covers it: it is the test's flake ticket."
            )),
            "{}",
            posts[0].body
        );
        assert_eq!(posts[0].ticket, Some(flake));
        assert_eq!(grouped(&store, b)[0]["covered"], json!(flake));
    }
}
