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
    /// tickets it failed on, by [`crate::conductor::test_identity`].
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
             WHERE e.name = 'wait_ci.failed' AND e.at >= ?1 AND t.repo = ?2
             UNION ALL
             SELECT n.value, e.ticket_id
             FROM events e JOIN tickets t ON t.id = e.ticket_id,
                  json_each(e.payload, '$.tests') n
             WHERE e.name = 'wait_ci.failed' AND e.at >= ?1 AND t.repo = ?2",
        )?;
        let rows = statement
            .query_map(params![since.0, repo], |row| {
                Ok((row.get::<_, Option<String>>(0)?, TicketId(row.get(1)?)))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let mut tests: BTreeMap<String, BTreeSet<TicketId>> = BTreeMap::new();
        for (test, ticket) in rows {
            // The verdict spells a test in full and marks a `fixes_main`
            // target; both are the one test a sighting names.
            let test = test.as_deref().map(crate::conductor::test_identity);
            if let Some(test) = test.filter(|test| !test.is_empty()) {
                tests.entry(test.to_string()).or_default().insert(ticket);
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
        let since = Timestamp(self.now().0 - window_ms);
        let covered = self.covering(repo, test, since)?;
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
    /// (or host) ticket, else the ticket main's quarantine lists it under (a
    /// `flake.sighted` naming it since `since`, so an entry since removed or
    /// moved is not taken for current), else the oldest open fix for red
    /// main whose failing names include it.
    fn covering(
        &self,
        repo: &str,
        test: &str,
        since: Timestamp,
    ) -> Result<Option<(TicketId, &'static str)>, StoreError> {
        if let Some(ticket) = self.open_flake_ticket_in(repo, test)? {
            return Ok(Some((ticket, "it is the test's flake ticket")));
        }
        let open = super::text(&TicketState::Open)?;
        let quarantined: Option<i64> = self
            .conn
            .query_row(
                "SELECT t.id FROM events e JOIN tickets t ON t.id = e.ticket_id
                 WHERE e.name = ?1 AND json_extract(e.payload, '$.test') = ?2
                   AND t.repo = ?3 AND t.state = ?4 AND e.at >= ?5
                 ORDER BY e.seq DESC LIMIT 1",
                params![super::flakes::FLAKE_SIGHTED, test, repo, open, since.0],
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
            .main_fixes(repo)?
            .into_iter()
            .find(|fix| fix.open && crate::conductor::is_main_fix_target(&fix.tests, test))
            .map(|fix| (fix.ticket, "it is an open fix for red main")))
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

    /// A `wait_ci.failed` with `tests` (the logs' names, for a repo with no
    /// `ci_verdict`) and `new`.
    fn failed_with(store: &Store, ticket: TicketId, new: &[&str], tests: &[&str]) {
        let payload = json!({"commit": "c1", "checks": ["test"], "new": new, "tests": tests});
        store
            .append_event(ticket, "wait_ci.failed", &payload)
            .unwrap();
    }

    /// The test names the verdict writes: the full identity, with the
    /// `fixes_main` mark on a `fixes_main` ticket, group as one test
    /// (F-5392).
    #[test]
    fn the_verdicts_spellings_of_one_test_group_as_one() {
        let (store, _clock) = store();
        let a = ticket(&store, "a", &[]).id;
        let b = ticket(&store, "b", &[]).id;
        failed(&store, a, &["yard/test (linux): yard store::same_test"]);
        failed(
            &store,
            b,
            &["yard/test (linux): yard store::same_test (fixes_main target)"],
        );
        seen(&store, a, "store::same_test");
        let posts = store.group_failures(REPO, 24 * HOUR_MS).unwrap();
        assert_eq!(posts.len(), 1, "{posts:?}");
        assert!(
            posts[0].body.contains("\nTest: store::same_test\n"),
            "{}",
            posts[0].body
        );
    }

    /// With no `ci_verdict`, `new` is empty and the tests are in `tests`
    /// (F-5399).
    #[test]
    fn failures_with_only_a_tests_list_group() {
        let (store, _clock) = store();
        let a = ticket(&store, "a", &[]).id;
        let b = ticket(&store, "b", &[]).id;
        failed_with(&store, a, &[], &["same_test", "job:ci/lint"]);
        failed_with(&store, b, &[], &["same_test"]);
        let posts = store.group_failures(REPO, 24 * HOUR_MS).unwrap();
        assert_eq!(posts.len(), 1, "{posts:?}");
        assert!(posts[0].body.contains("\nTest: same_test\n"));
    }

    /// An open fix for red main covers only the tests its filing names, and
    /// of several the one naming this test is the one the alert names
    /// (F-5393).
    #[test]
    fn only_an_open_main_fix_naming_the_test_covers_it() {
        let (store, clock) = store();
        let a = ticket(&store, "a", &[]).id;
        let b = ticket(&store, "b", &[]).id;
        let fix = |run: &str, tests: &[&str]| {
            let tests: Vec<String> = tests.iter().map(|t| t.to_string()).collect();
            store
                .file_main_fix(&new_ticket("Fix red main", &[]), "c0", run, &tests, "red")
                .unwrap()
                .unwrap()
        };
        let other = fix("r1", &["other_test"]);
        failed(&store, a, &["same_test"]);
        failed(&store, b, &["same_test"]);
        let posts = store.group_failures(REPO, 24 * HOUR_MS).unwrap();
        assert_eq!(posts.len(), 1);
        assert!(
            posts[0].body.ends_with("No open ticket covers it."),
            "{}",
            posts[0].body
        );
        assert_eq!(posts[0].ticket, None);

        let covering = fix("r2", &["same_test"]);
        let c = ticket(&store, "c", &[]).id;
        let d = ticket(&store, "d", &[]).id;
        clock.advance(Duration::from_secs(25 * 60 * 60));
        failed(&store, c, &["same_test"]);
        failed(&store, d, &["same_test"]);
        let posts = store.group_failures(REPO, 24 * HOUR_MS).unwrap();
        assert_eq!(posts.len(), 1, "{posts:?}");
        assert_ne!(covering, other);
        assert!(
            posts[0].body.ends_with(&format!(
                "{covering} covers it: it is an open fix for red main."
            )),
            "{}",
            posts[0].body
        );
    }

    /// A quarantine sighting names its ticket only inside the window, and an
    /// open flake ticket of another repo covers nothing here (F-5403,
    /// F-5400).
    #[test]
    fn a_stale_quarantine_note_and_another_repos_flake_ticket_cover_nothing() {
        let (store, clock) = store();
        let quarantine = ticket(&store, "Quarantined", &[]).id;
        let mut elsewhere = new_ticket("Flaky test: t::flaky", &[]);
        elsewhere.repo = "example/other".to_string();
        store.new_ticket(&elsewhere).unwrap();
        store
            .append_event(quarantine, "flake.sighted", &json!({"test": "t::flaky"}))
            .unwrap();
        clock.advance(Duration::from_secs(25 * 60 * 60));
        let a = ticket(&store, "a", &[]).id;
        let b = ticket(&store, "b", &[]).id;
        seen(&store, a, "t::flaky");
        seen(&store, b, "t::flaky");
        let posts = store.group_failures(REPO, 24 * HOUR_MS).unwrap();
        assert_eq!(posts.len(), 1);
        assert!(
            posts[0].body.ends_with("No open ticket covers it."),
            "{}",
            posts[0].body
        );

        // A sighting inside the window is current.
        let c = ticket(&store, "c", &[]).id;
        clock.advance(Duration::from_secs(25 * 60 * 60));
        store
            .append_event(quarantine, "flake.sighted", &json!({"test": "t::flaky"}))
            .unwrap();
        seen(&store, b, "t::flaky");
        seen(&store, c, "t::flaky");
        let posts = store.group_failures(REPO, 24 * HOUR_MS).unwrap();
        assert_eq!(posts.len(), 1);
        assert!(
            posts[0].body.ends_with(&format!(
                "{quarantine} covers it: main's quarantine lists the test under it."
            )),
            "{}",
            posts[0].body
        );
    }
}
