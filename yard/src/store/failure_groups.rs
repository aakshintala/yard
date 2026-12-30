//! One CI failure on many tickets (pipeline.md, "One failure on many
//! tickets"): the same test failing on two or more of a repo's tickets
//! within the repo's `failure_group_hours` raises one alert to the repo's
//! role, once per test per window. Tests reaching the threshold on the same
//! tickets in one pass share a post and retain one grouping event apiece. A
//! failure known only by its job's name is
//! in no group: the name shows no shared cause (t-1720). A failure older than
//! the merge of the test's closed flake ticket is not counted, unless its
//! head holds that fix.

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::{OptionalExtension, params};
use serde_json::json;

use super::posts::{NewPost, Post, PostKind};
use super::{Store, StoreError, TicketState};
use crate::values::ids::{CommitSha, TicketId, Timestamp};

/// One failure of a test: its ticket, when it was recorded and the head it
/// failed on, when the event names one.
struct Sighting {
    ticket: TicketId,
    at: Timestamp,
    head: Option<CommitSha>,
}

/// `{test, tickets, post, covered}`: on the newest ticket of a group, the
/// alert `post` that told the repo's role `test` failed on each of
/// `tickets` within the window; `covered` is the open ticket that covers
/// the test (its flake ticket, the one main's quarantine lists it under, or
/// the repo's fix for red main), or `null`. While one is newer than the
/// window, the test raises no other alert. The conductor reads it as no
/// event.
pub(crate) const FAILURE_GROUPED: &str = "ci.failure_grouped";

/// `{commit, tests, jobs}`: on a ticket whose pipeline has no `fix_ci` job, the
/// tests (or `job:<workflow>/<job>` names) of a CI failure that stood after
/// the rerun and that main's own red does not forgive, where a `fix_ci`
/// pipeline writes `wait_ci.failed`. The failure groups count it as that
/// event's `new` and `tests`; the conductor reads it as no event. `jobs`, as
/// `wait_ci.failed` has it, lists the entries of `tests` that name a job and
/// no test.
pub(crate) const CI_TESTS_FAILED: &str = "ci.tests_failed";

/// The events the failure groups read, as the partial index
/// `events_failures` names them: a read that says this uses it, and costs
/// what those events are, not every event of the window (t-1748).
const FAILURE_EVENTS: &str = "e.name IN ('flake.seen', 'wait_ci.failed', 'ci.tests_failed', \
                              'ci.failure_grouped')";

/// The fewest tickets a test must fail on to group.
const GROUP_TICKETS: usize = 2;

impl Store {
    /// Record on `ticket` that `tests` failed on `commit` and stood
    /// ([`CI_TESTS_FAILED`]); nothing when `tests` is empty.
    pub fn note_failed_tests(
        &self,
        ticket: TicketId,
        commit: &str,
        tests: &[String],
        jobs: &[String],
    ) -> Result<(), StoreError> {
        if tests.is_empty() {
            return Ok(());
        }
        let mut payload = json!({ "commit": commit, "tests": tests });
        if !jobs.is_empty() {
            payload["jobs"] = json!(jobs);
        }
        self.append_event(ticket, CI_TESTS_FAILED, &payload)?;
        Ok(())
    }

    /// Alert `repo`'s role about tests that failed on two or more
    /// of the repo's tickets since `window_ms` ago and has had no alert in
    /// that time. A failure is a `flake.seen` (a pass on rerun included) or
    /// a test of a `wait_ci.failed`'s `new` or `tests` (a `ci.tests_failed`'s
    /// `tests`, on a pipeline with no `fix_ci` job), so one main's own red
    /// forgave does not count. A failure that names only its job or check (a
    /// name [`crate::values::failure_identity::names_no_test`] tells, or an entry its event
    /// lists in `jobs`) and a stale quarantine entry are none. A repo's `failed_test_pattern` can name the cause a job with no
    /// tests prints, which then groups as a test does.
    /// Returns the posts written. No head is known to hold a flake fix:
    /// [`Store::group_failures_with`] asks git.
    pub fn group_failures(&self, repo: &str, window_ms: i64) -> Result<Vec<Post>, StoreError> {
        self.group_failures_with(repo, window_ms, &|_, _| false)
    }

    /// Alerts as described above. `holds(fix, head)` says whether
    /// `head` holds the commit `fix`; it is asked only of a
    /// failure older than the merge of the test's closed flake ticket.
    pub fn group_failures_with(
        &self,
        repo: &str,
        window_ms: i64,
        holds: &dyn Fn(&CommitSha, &CommitSha) -> bool,
    ) -> Result<Vec<Post>, StoreError> {
        let since = Timestamp(self.now().0 - window_ms);
        let mut posts = Vec::new();
        // Read once, so a test already told of costs neither a read nor the
        // write lock on each tick.
        let told = self.grouped_tests(repo, since)?;
        let mut groups: BTreeMap<BTreeSet<TicketId>, Vec<String>> = BTreeMap::new();
        for (test, sightings) in self.failed_tests(repo, since)? {
            let mut tickets: BTreeSet<_> = sightings.iter().map(|seen| seen.ticket).collect();
            if tickets.len() < GROUP_TICKETS || told.contains(&test) {
                continue;
            }
            // Read the flake ticket only for a test that would group.
            if let Some((fix, merged)) = self.closed_flake_fix(repo, &test)? {
                tickets = sightings
                    .iter()
                    .filter(|seen| {
                        seen.at >= merged
                            || seen.head.as_ref().is_some_and(|head| holds(&fix, head))
                    })
                    .map(|seen| seen.ticket)
                    .collect();
            }
            if tickets.len() >= GROUP_TICKETS {
                groups.entry(tickets).or_default().push(test);
            }
        }
        for (tickets, tests) in groups {
            let Some(&newest) = tickets.iter().next_back() else {
                continue;
            };
            let post = self.atomically(|| {
                // Another pass may have alerted on some tests meanwhile.
                let told = self.grouped_tests(repo, since)?;
                let tests: Vec<_> = tests
                    .iter()
                    .filter(|test| !told.contains(*test))
                    .cloned()
                    .collect();
                if tests.is_empty() {
                    return Ok(None);
                }
                self.alert_group(repo, &tests, &tickets, newest, window_ms)
                    .map(Some)
            })?;
            posts.extend(post);
        }
        Ok(posts)
    }

    /// The test names recorded for a shared failure-group alert.
    pub(crate) fn failure_group_tests(&self, post: i64) -> Result<Vec<String>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT json_extract(e.payload, '$.test') FROM events e INDEXED BY events_failures \
             WHERE {FAILURE_EVENTS} AND e.name = 'ci.failure_grouped' \
             AND json_extract(e.payload, '$.post') = ?1 ORDER BY e.seq",
        ))?;
        let tests = statement
            .query_map([post], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        Ok(tests)
    }

    /// The fix commit of a closed flake ticket of `test` and when its merge
    /// was recorded, the latest merge of them. An open ticket beside it does
    /// not hide it.
    fn closed_flake_fix(
        &self,
        repo: &str,
        test: &str,
    ) -> Result<Option<(CommitSha, Timestamp)>, StoreError> {
        let mut latest: Option<(CommitSha, Timestamp)> = None;
        for ticket in self.flake_tickets_in(repo, test)? {
            if self.ticket(ticket)?.state != TicketState::Closed {
                continue;
            }
            if let Some((fix, merged)) = self.merged_fix_of(ticket, test)?
                && latest.as_ref().is_none_or(|(_, at)| merged > *at)
            {
                latest = Some((fix, merged));
            }
        }
        Ok(latest)
    }

    /// Each test that failed on a ticket of `repo` since `since`, with its
    /// failures, by [`crate::values::failure_identity::identity`].
    fn failed_tests(
        &self,
        repo: &str,
        since: Timestamp,
    ) -> Result<BTreeMap<String, Vec<Sighting>>, StoreError> {
        let from = "FROM events e INDEXED BY events_failures
                    CROSS JOIN tickets t ON t.id = e.ticket_id";
        let mut statement = self.conn.prepare(&format!(
            "SELECT json_extract(e.payload, '$.test'), e.ticket_id, e.at,
                    json_extract(e.payload, '$.commit')
             {from}
             WHERE {FAILURE_EVENTS} AND e.name = 'flake.seen'
               AND e.at >= ?1 AND t.repo = ?2
             UNION ALL
             SELECT n.value, e.ticket_id, e.at, json_extract(e.payload, '$.commit')
             {from} CROSS JOIN json_each(e.payload, '$.new') n
             WHERE {FAILURE_EVENTS} AND e.name = 'wait_ci.failed'
               AND e.at >= ?1 AND t.repo = ?2
               AND n.value NOT IN (SELECT value FROM json_each(e.payload, '$.jobs'))
               AND n.value NOT IN (SELECT value FROM json_each(e.payload, '$.build_failed'))
             UNION ALL
             SELECT n.value, e.ticket_id, e.at, json_extract(e.payload, '$.commit')
             {from} CROSS JOIN json_each(e.payload, '$.tests') n
             WHERE {FAILURE_EVENTS} AND e.name IN ('wait_ci.failed', 'ci.tests_failed')
               AND e.at >= ?1 AND t.repo = ?2
               AND n.value NOT IN (SELECT value FROM json_each(e.payload, '$.jobs'))
               AND n.value NOT IN (SELECT value FROM json_each(e.payload, '$.build_failed'))"
        ))?;
        let rows = statement
            .query_map(params![since.0, repo], |row| {
                let sighting = Sighting {
                    ticket: TicketId(row.get(1)?),
                    at: Timestamp(row.get(2)?),
                    head: row.get::<_, Option<String>>(3)?.map(CommitSha),
                };
                Ok((row.get::<_, Option<String>>(0)?, sighting))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let mut tests: BTreeMap<String, Vec<Sighting>> = BTreeMap::new();
        for (test, sighting) in rows {
            // A job's name alone shows no shared cause: a job that checks each
            // branch's own diff fails for each branch's own reason (t-1720).
            let test = test.filter(|test| !crate::values::failure_identity::names_no_test(test));
            // The verdict spells a test in full and marks a `fixes_main`
            // target; both are the one test a sighting names.
            // A stale quarantine entry is the branch's own file, never a test
            // failing on two tickets (t-1252).
            let test = test
                .as_deref()
                .map(crate::values::failure_identity::identity);
            let test =
                test.filter(|test| !crate::values::failure_identity::is_stale_quarantine(test));
            if let Some(test) = test.filter(|test| !test.is_empty()) {
                tests.entry(test.to_string()).or_default().push(sighting);
            }
        }
        Ok(tests)
    }

    /// The tests of `repo` whose group had its alert since `since`.
    fn grouped_tests(&self, repo: &str, since: Timestamp) -> Result<BTreeSet<String>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT json_extract(e.payload, '$.test')
             FROM events e INDEXED BY events_failures
             CROSS JOIN tickets t ON t.id = e.ticket_id
             WHERE {FAILURE_EVENTS} AND e.name = ?1 AND e.at >= ?2 AND t.repo = ?3"
        ))?;
        let rows = statement.query_map(params![FAILURE_GROUPED, since.0, repo], |row| {
            row.get::<_, Option<String>>(0)
        })?;
        Ok(rows
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .flatten()
            .collect())
    }

    /// Inside the caller's transaction: post the group's alert to `repo`'s
    /// role and record it on `newest`, the newest of `tickets`.
    fn alert_group(
        &self,
        repo: &str,
        tests: &[String],
        tickets: &BTreeSet<TicketId>,
        newest: TicketId,
        window_ms: i64,
    ) -> Result<Post, StoreError> {
        let since = Timestamp(self.now().0 - window_ms);
        let covered: Vec<_> = tests
            .iter()
            .map(|test| self.covering(repo, test, since))
            .collect::<Result<_, _>>()?;
        let names = tickets
            .iter()
            .map(TicketId::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        let hours = window_ms / (60 * 60 * 1000);
        // One post template (console-api.md): a short headline, the test
        // and tickets on lines of their own.
        let mut body = if tests.len() == 1 {
            format!(
                "One test failed on {} tickets in {hours} hours\n\nTest: {}\nTickets of {repo}: {names}\n",
                tickets.len(),
                tests[0]
            )
        } else {
            format!(
                "{} tests failed on {} tickets in {hours} hours\n\nTests: {}\nTickets of {repo}: {names}\n",
                tests.len(),
                tickets.len(),
                tests.join(", ")
            )
        };
        if tests.len() == 1 {
            body.push_str(&match &covered[0] {
                Some((ticket, why)) => format!("{ticket} covers it: {why}."),
                None => "No open ticket covers it.".to_string(),
            });
        } else {
            for (test, cover) in tests.iter().zip(&covered) {
                body.push_str(&match cover {
                    Some((ticket, why)) => format!("{test}: {ticket} covers it: {why}.\n"),
                    None => format!("{test}: No open ticket covers it.\n"),
                });
            }
        }
        let role = self.repo_role(repo);
        let post = self.new_post(&NewPost {
            sender: super::YARDD.to_string(),
            addressee: Some(role),
            kind: PostKind::Alert,
            ticket: if tests.len() == 1 {
                covered[0].as_ref().map(|(ticket, _)| *ticket)
            } else {
                None
            },
            reply_to: None,
            body,
        })?;
        for (test, covered) in tests.iter().zip(covered) {
            let payload = json!({
                "test": test,
                "tickets": tickets,
                "post": post.id,
                "covered": covered.map(|(ticket, _)| ticket),
            });
            self.append_event(newest, FAILURE_GROUPED, &payload)?;
        }
        Ok(post)
    }

    /// The roles told of a failed check outside `repo`'s `main_checks`.
    pub(crate) fn outside_main_roles(&self, repo: &str) -> crate::values::authority::RoleList {
        self.routing.alerts.outside_main(|| self.repo_role(repo))
    }

    /// `repo`'s `[repos.<name>] role`, else its triage role.
    pub(super) fn repo_role(&self, repo: &str) -> String {
        self.routing.repo_role(repo).to_string()
    }

    /// The open ticket of `repo` that main's quarantine listed `test` under
    /// at the repo's newest sighting of `test` since `since`: the quarantine
    /// note (`flake.sighted` with `quarantine`) written in that sighting's
    /// own transaction, naming the ticket it was seen on. A sighting with no
    /// such note found the test unlisted, so an entry since removed covers
    /// nothing; a note of another kind (`--into`, a close under way) is no
    /// quarantine, and an older sighting's note is not this one's.
    fn quarantine_ticket(
        &self,
        repo: &str,
        test: &str,
        since: Timestamp,
    ) -> Result<Option<TicketId>, StoreError> {
        let open = super::text(&TicketState::Open)?;
        let listed: Option<i64> = self
            .conn
            .query_row(
                "SELECT n.ticket_id
                 FROM events s
                 JOIN tickets st ON st.id = s.ticket_id AND st.repo = ?3
                 JOIN events n ON n.name = ?1 AND n.seq < s.seq
                  AND json_extract(n.payload, '$.test') = ?2
                  AND json_extract(n.payload, '$.quarantine') = 1
                  AND json_extract(n.payload, '$.on') = 't-' || s.ticket_id
                 JOIN tickets nt ON nt.id = n.ticket_id AND nt.repo = ?3
                  AND nt.state = ?4
                 WHERE s.name = 'flake.seen' AND s.at >= ?5
                   AND json_extract(s.payload, '$.test') = ?2
                   AND s.seq = (
                       SELECT MAX(s2.seq) FROM events s2
                       JOIN tickets t2 ON t2.id = s2.ticket_id AND t2.repo = ?3
                       WHERE s2.name = 'flake.seen'
                         AND json_extract(s2.payload, '$.test') = ?2)
                   AND NOT EXISTS (
                       SELECT 1 FROM events m
                       WHERE m.name = 'flake.seen' AND m.ticket_id = s.ticket_id
                         AND json_extract(m.payload, '$.test') = ?2
                         AND m.seq > n.seq AND m.seq < s.seq)
                 ORDER BY n.seq DESC LIMIT 1",
                params![super::flakes::FLAKE_SIGHTED, test, repo, open, since.0],
                |row| row.get(0),
            )
            .optional()?;
        Ok(listed.map(TicketId))
    }

    /// The open ticket of `repo` that covers `test`, and how: its flake
    /// (or host) ticket, else the ticket main's quarantine lists it under
    /// ([`Store::quarantine_ticket`]), else the oldest open fix for red main
    /// whose failing names include it.
    fn covering(
        &self,
        repo: &str,
        test: &str,
        since: Timestamp,
    ) -> Result<Option<(TicketId, &'static str)>, StoreError> {
        if let Some(ticket) = self.open_flake_ticket_in(repo, test)? {
            return Ok(Some((ticket, "it is the test's flake ticket")));
        }
        if let Some(ticket) = self.quarantine_ticket(repo, test, since)? {
            return Ok(Some((ticket, "main's quarantine lists the test under it")));
        }
        Ok(self
            .main_fixes(repo)?
            .into_iter()
            .find(|fix| fix.open && crate::values::failure_identity::is_target(&fix.tests, test))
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
    fn sightings_before_flake_fix_merge_do_not_alert() {
        let (store, clock) = store();
        let a = ticket(&store, "a", &[]).id;
        let b = ticket(&store, "b", &[]).id;
        let flake = ticket(&store, "Flaky test: t::flaky", &[]).id;
        seen(&store, a, "t::flaky");
        seen(&store, b, "t::flaky");
        clock.advance(Duration::from_secs(60));
        store
            .append_event(flake, "merge.done", &json!({"pr": 1, "commit": "fix"}))
            .unwrap();
        store.close(flake).unwrap();
        let posts = store.group_failures(REPO, 24 * HOUR_MS).unwrap();
        assert!(posts.is_empty(), "{posts:?}");
    }

    #[test]
    fn sightings_on_heads_holding_the_fix_alert() {
        let (store, clock) = store();
        let a = ticket(&store, "a", &[]).id;
        let b = ticket(&store, "b", &[]).id;
        let flake = ticket(&store, "Flaky test: t::flaky", &[]).id;
        for (ticket, head) in [(a, "with-a"), (b, "with-b")] {
            let payload = json!({ "test": "t::flaky", "commit": head });
            store.append_event(ticket, "flake.seen", &payload).unwrap();
        }
        clock.advance(Duration::from_secs(60));
        store
            .append_event(flake, "merge.done", &json!({"pr": 1, "commit": "fix"}))
            .unwrap();
        store.close(flake).unwrap();
        let holds =
            |fix: &CommitSha, head: &CommitSha| fix.0 == "fix" && head.0.starts_with("with-");
        let posts = store
            .group_failures_with(REPO, 24 * HOUR_MS, &holds)
            .unwrap();
        assert_eq!(posts.len(), 1, "{posts:?}");
    }

    #[test]
    fn an_open_flake_ticket_does_not_hide_the_closed_fix() {
        let (store, clock) = store();
        let a = ticket(&store, "a", &[]).id;
        let b = ticket(&store, "b", &[]).id;
        let fixed = ticket(&store, "Flaky test: t::flaky", &[]).id;
        seen(&store, a, "t::flaky");
        seen(&store, b, "t::flaky");
        clock.advance(Duration::from_secs(60));
        let merged = json!({"pr": 1, "commit": "fix"});
        store.append_event(fixed, "merge.done", &merged).unwrap();
        store.close(fixed).unwrap();
        ticket(&store, "Flaky test: t::flaky", &[]);
        let posts = store.group_failures(REPO, 24 * HOUR_MS).unwrap();
        assert!(posts.is_empty(), "{posts:?}");
    }

    #[test]
    fn shared_failures_on_same_tickets_raise_one_alert() {
        let (store, _clock) = store();
        let a = ticket(&store, "a", &[]).id;
        let b = ticket(&store, "b", &[]).id;
        failed(&store, a, &["test_one", "test_two"]);
        failed(&store, b, &["test_one", "test_two"]);
        let posts = store.group_failures(REPO, 24 * HOUR_MS).unwrap();
        assert_eq!(posts.len(), 1, "{posts:?}");
        assert!(posts[0].body.contains("test_one"));
        assert!(posts[0].body.contains("test_two"));
        let events = grouped(&store, b);
        assert_eq!(events.len(), 2);
        assert!(events.iter().all(|event| event["post"] == posts[0].id));
        store
            .resolve_topic(
                posts[0].id,
                &posts[0].addressee,
                Some("the tests share one cause"),
            )
            .unwrap();
        assert!(!store.topic(posts[0].id).unwrap().open);
        assert!(store.group_failures(REPO, 24 * HOUR_MS).unwrap().is_empty());
    }

    #[test]
    fn build_caused_failures_are_not_grouped_but_other_tests_are() {
        let (store, _clock) = store();
        let a = ticket(&store, "a", &[]).id;
        let b = ticket(&store, "b", &[]).id;
        for ticket in [a, b] {
            store
                .append_event(
                    ticket,
                    "wait_ci.failed",
                    &json!({
                        "commit": "c1", "new": ["builds_program", "real_failure"],
                        "build_failed": ["builds_program"]
                    }),
                )
                .unwrap();
        }
        let posts = store.group_failures(REPO, 24 * HOUR_MS).unwrap();
        assert_eq!(posts.len(), 1);
        assert!(posts[0].body.contains("real_failure"));
        assert!(!posts[0].body.contains("builds_program"));
    }

    #[test]
    fn build_failed_names_in_tests_are_excluded_from_grouping() {
        let (store, _) = store();
        let a = ticket(&store, "a", &[]).id;
        let b = ticket(&store, "b", &[]).id;
        for id in [a, b] {
            store
                .append_event(
                    id,
                    "wait_ci.failed",
                    &json!({
                        "tests": ["builds_program", "real_failure"],
                        "build_failed": ["builds_program"]
                    }),
                )
                .unwrap();
        }
        let posts = store.group_failures(REPO, 24 * HOUR_MS).unwrap();
        assert_eq!(posts.len(), 1);
        assert!(posts[0].body.contains("real_failure"));
        assert!(!posts[0].body.contains("builds_program"));
    }

    #[test]
    fn thirteen_tests_on_two_tickets_share_an_alert() {
        let (store, _clock) = store();
        let a = ticket(&store, "a", &[]).id;
        let b = ticket(&store, "b", &[]).id;
        let tests: Vec<_> = (0..13).map(|n| format!("test_{n}")).collect();
        let names: Vec<_> = tests.iter().map(String::as_str).collect();
        failed(&store, a, &names);
        failed(&store, b, &names);
        let posts = store.group_failures(REPO, 24 * HOUR_MS).unwrap();
        assert_eq!(posts.len(), 1);
        let visible = format!(
            "{}\n{}",
            posts[0].body,
            posts[0].detail.as_deref().unwrap_or("")
        );
        for name in &tests {
            assert!(visible.contains(name), "{name}: {visible}");
        }
        let events = grouped(&store, b);
        assert_eq!(events.len(), 13);
        assert!(events.iter().all(|event| event["post"] == posts[0].id));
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
        seen(&store, a, "t::flaky");
        seen(&store, b, "t::flaky");
        // A failure main's red forgave is in `checks` only, not `new`.
        failed(&store, c, &[]);
        assert!(store.group_failures(REPO, 24 * HOUR_MS).unwrap().is_empty());
        seen(&store, c, "t::flaky");
        let posts = store.group_failures(REPO, 24 * HOUR_MS).unwrap();
        assert_eq!(posts.len(), 1);
        assert!(posts[0].body.contains("\nTest: t::flaky\n"));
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

    /// A job that checks each branch's own diff fails under one name for
    /// unrelated causes: the name alone is no shared failure (t-1720).
    #[test]
    fn one_job_name_with_no_known_cause_is_no_shared_failure() {
        let (store, _clock) = store();
        let a = ticket(&store, "a", &[]).id;
        let b = ticket(&store, "b", &[]).id;
        let job = "job:Mutants (shard 2, base 39e2e7ea)";
        failed_with(&store, a, &[], &[job]);
        failed_with(&store, b, &[], &[job]);
        let posts = store.group_failures(REPO, 24 * HOUR_MS).unwrap();
        assert!(posts.is_empty(), "{posts:?}");
    }

    /// The same holds for a sighting of a job or a whole check, and for the
    /// entries a failure lists in `jobs` (t-1720).
    #[test]
    fn no_spelling_of_a_failure_without_a_test_groups() {
        let (store, _clock) = store();
        let a = ticket(&store, "a", &[]).id;
        let b = ticket(&store, "b", &[]).id;
        let jobs = [
            "ci/mutants ended failure",
            "ci/test: no junit.xml in the artifact",
        ]
        .map(String::from);
        for id in [a, b] {
            seen(&store, id, "job:ci/lint");
            seen(&store, id, "check:example/widgets");
            // A pipeline with a `fix_ci` job, and one without.
            let payload = json!({"commit": "c1", "checks": ["test"], "new": jobs, "jobs": jobs});
            store.append_event(id, "wait_ci.failed", &payload).unwrap();
            store.note_failed_tests(id, "c2", &jobs, &jobs).unwrap();
        }
        let posts = store.group_failures(REPO, 24 * HOUR_MS).unwrap();
        assert!(posts.is_empty(), "{posts:?}");
    }

    /// A test whose name reads like a job entry is still a test: only `jobs`
    /// says which entries name a job (t-1720).
    #[test]
    fn a_test_named_like_a_job_entry_still_groups() {
        for test in [
            "ci/test: suite request ended failure",
            "ci/test: yard a/b uploaded no report",
            "ci/test: binary search has no result",
            "job::tests::claims",
            "check::tests::passes",
        ] {
            let (store, _clock) = store();
            let a = ticket(&store, "a", &[]).id;
            let b = ticket(&store, "b", &[]).id;
            failed(&store, a, &[test]);
            failed(&store, b, &[test]);
            let posts = store.group_failures(REPO, 24 * HOUR_MS).unwrap();
            assert_eq!(posts.len(), 1, "{test}: {posts:?}");
        }
    }

    /// A cause the repo's `failed_test_pattern` reads from a job's log
    /// groups when two tickets share it, and not when each has its own
    /// (t-1720).
    #[test]
    fn a_cause_the_repos_pattern_names_groups_only_when_it_is_the_same() {
        use crate::ports::github::{FailedTestPattern, log_failed_tests};
        let pattern = FailedTestPattern::new(r"^MISSED (\S+): ").unwrap();
        let cause = |at: &str| {
            let log = format!("2026-12-24T10:00:00.0000000Z MISSED {at}: replace f with ()");
            log_failed_tests(Some(&pattern), &log)
        };
        let (store, _clock) = store();
        let a = ticket(&store, "a", &[]).id;
        let b = ticket(&store, "b", &[]).id;
        let c = ticket(&store, "c", &[]).id;
        store
            .note_failed_tests(a, "c1", &cause("src/lua.rs:1112:9"), &[])
            .unwrap();
        store
            .note_failed_tests(b, "c2", &cause("src/delete.rs:325:47"), &[])
            .unwrap();
        assert!(store.group_failures(REPO, 24 * HOUR_MS).unwrap().is_empty());

        store
            .note_failed_tests(c, "c3", &cause("src/lua.rs:1112:9"), &[])
            .unwrap();
        let posts = store.group_failures(REPO, 24 * HOUR_MS).unwrap();
        assert_eq!(posts.len(), 1, "{posts:?}");
        assert!(
            posts[0].body.contains(&format!(
                "\nTest: src/lua.rs:1112:9\nTickets of {REPO}: {a}, {c}\n"
            )),
            "{}",
            posts[0].body
        );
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

    /// A sighting of `test` on `ticket` as yard writes it when main's
    /// quarantine lists the test under `listed`, or does not.
    fn sighted(store: &Store, ticket: TicketId, test: &str, listed: Option<TicketId>) {
        let held = store_held(store, ticket);
        let file = [(test.to_string(), new_ticket("Flaky test", &[]))];
        let listed: Vec<(String, TicketId)> = listed
            .map(|listed| (test.to_string(), listed))
            .into_iter()
            .collect();
        let then = [("flake.seen".to_string(), json!({ "test": test }))];
        store
            .file_seen_unless_quarantined(
                held,
                "flake.seen",
                "flake.filed",
                &file,
                crate::store::Quarantine {
                    listed: &listed,
                    filing: false,
                },
                &then,
            )
            .unwrap();
    }

    fn store_held(store: &Store, ticket: TicketId) -> crate::store::Held<'static> {
        let lease = Duration::from_secs(600);
        store.claim(ticket, "lane", lease).unwrap();
        crate::store::Held {
            ticket,
            holder: "lane",
            lease,
        }
    }

    /// Only the quarantine note of the repo's newest sighting names the
    /// ticket: a note of another kind, a note of an older sighting (the
    /// entry since removed) and another repo's flake ticket cover nothing
    /// (F-5403, F-5400).
    #[test]
    fn only_the_newest_sightings_quarantine_note_covers_the_test() {
        let (store, clock) = store();
        let quarantine = ticket(&store, "Quarantined", &[]).id;
        let mut elsewhere = new_ticket("Flaky test: t::flaky", &[]);
        elsewhere.repo = "example/other".to_string();
        store.new_ticket(&elsewhere).unwrap();
        let a = ticket(&store, "a", &[]).id;
        let b = ticket(&store, "b", &[]).id;
        let c = ticket(&store, "c", &[]).id;
        let covered = |store: &Store| {
            let posts = store.group_failures(REPO, 24 * HOUR_MS).unwrap();
            assert_eq!(posts.len(), 1, "{posts:?}");
            posts[0].body.clone()
        };

        // A note that only tracks the test (`--into`, a close under way)
        // is no quarantine, whatever its age.
        store
            .append_event(
                quarantine,
                "flake.sighted",
                &json!({"test": "t::flaky", "on": a}),
            )
            .unwrap();
        seen(&store, a, "t::flaky");
        seen(&store, b, "t::flaky");
        assert!(covered(&store).ends_with("No open ticket covers it."));

        // Main lists the test under `quarantine` at both sightings.
        clock.advance(Duration::from_secs(25 * 60 * 60));
        sighted(&store, b, "t::flaky", Some(quarantine));
        sighted(&store, c, "t::flaky", Some(quarantine));
        let body = covered(&store);
        assert!(
            body.ends_with(&format!(
                "{quarantine} covers it: main's quarantine lists the test under it."
            )),
            "{body}"
        );

        // The entry is removed: the newest sighting finds the test
        // unlisted, so the earlier notes, still inside the window, cover
        // nothing.
        clock.advance(Duration::from_secs(25 * 60 * 60));
        sighted(&store, b, "t::flaky", Some(quarantine));
        sighted(&store, c, "t::flaky", None);
        let body = covered(&store);
        assert!(body.ends_with("No open ticket covers it."), "{body}");
    }

    /// The dispatcher groups on every tick, so what a repo's repeat
    /// failures cost must not be one read of the window's events each
    /// (t-1748).
    #[test]
    fn grouping_reads_the_window_no_more_often_for_more_failing_tests() {
        let (mut store, clock) = store();
        let work = crate::store::testing::count_work(&mut store);
        let a = ticket(&store, "a", &[]).id;
        let b = ticket(&store, "b", &[]).id;
        // The window's other events, older than the failures.
        store
            .atomically(|| {
                for n in 0..2_000 {
                    store.append_event(a, "other", &json!({ "n": n }))?;
                }
                Ok::<_, StoreError>(())
            })
            .unwrap();
        clock.advance(Duration::from_secs(60));
        // The SQL steps, in thousands, of a tick with nothing new to say.
        let quiet_tick = |tests: std::ops::Range<usize>| {
            for n in tests {
                seen(&store, a, &format!("t::flaky_{n}"));
                seen(&store, b, &format!("t::flaky_{n}"));
            }
            store.group_failures(REPO, 24 * HOUR_MS).unwrap();
            let before = work.taken().1;
            assert!(store.group_failures(REPO, 24 * HOUR_MS).unwrap().is_empty());
            work.taken().1 - before
        };
        let one = quiet_tick(0..1);
        let twenty = quiet_tick(1..20);
        assert!(
            // The unit is a thousand steps, and one test's tick costs less.
            twenty < 3 * one.max(1),
            "{one}k steps with one failing test, {twenty}k with twenty"
        );
    }
}
