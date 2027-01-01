//! Check receipts (`docs/design/pipeline.md`, section 5): a passed local
//! check of a tree, by a command, on a host, which answers the next check of
//! the same five values within the repo's `receipt_days`.

use std::collections::BTreeSet;
use std::time::Duration;

use rusqlite::{OptionalExtension, params};

use super::{Store, StoreError};
use crate::values::ids::{JobId, TicketId};

/// What a receipt is keyed by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReceiptKey {
    pub repo: String,
    /// The git tree of the checked commit.
    pub tree: String,
    /// [`command_hash`] of the check's command line and `check_env`.
    pub command_hash: String,
    /// The host's tools version (worker.md section 9).
    pub tools: String,
    pub host: String,
}

/// The hex SHA-256 of `parts`, each ended by a NUL so no two lists hash
/// alike: the check's command line, then each `check_env` entry as
/// configured, yard's before the host's.
pub fn command_hash(parts: &[String]) -> String {
    let mut context = ring::digest::Context::new(&ring::digest::SHA256);
    for part in parts {
        context.update(part.as_bytes());
        context.update(&[0]);
    }
    context
        .finish()
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

impl Store {
    /// Record that the check `job` passed for `key`.
    pub fn write_receipt(&self, key: &ReceiptKey, job: JobId) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO check_receipts (repo, tree, command_hash, tools, host, job, at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                key.repo,
                key.tree,
                key.command_hash,
                key.tools,
                key.host,
                job.0,
                self.now().0
            ],
        )?;
        Ok(())
    }

    /// The job of the newest receipt for `key` written within `within`.
    pub fn receipt(&self, key: &ReceiptKey, within: Duration) -> Result<Option<JobId>, StoreError> {
        let within = i64::try_from(within.as_millis()).unwrap_or(i64::MAX);
        let since = self.now().0.saturating_sub(within);
        Ok(self
            .conn
            .query_row(
                "SELECT job FROM check_receipts
                 WHERE repo = ?1 AND tree = ?2 AND command_hash = ?3 AND tools = ?4
                   AND host = ?5 AND at >= ?6
                 ORDER BY at DESC, id DESC LIMIT 1",
                params![
                    key.repo,
                    key.tree,
                    key.command_hash,
                    key.tools,
                    key.host,
                    since
                ],
                |row| row.get(0),
            )
            .optional()?
            .map(JobId))
    }

    /// The hosts a host check of `ticket` made a scratch checkout on, each
    /// once, in order: those an `host_check.worktree_made` names, recorded
    /// before the check runs so one that never passed counts, and those its
    /// checks left a receipt on (a ticket from before the event). Whether
    /// the repo's config still names the host does not matter (t-1065).
    pub fn check_hosts(&self, ticket: TicketId) -> Result<Vec<String>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT json_extract(payload, '$.host') FROM events
               WHERE ticket_id = ?1 AND name = 'host_check.worktree_made'
             UNION
             SELECT check_receipts.host FROM check_receipts
               JOIN jobs ON jobs.id = check_receipts.job
               JOIN runs ON runs.id = jobs.run_id
               WHERE runs.ticket_id = ?1
             ORDER BY 1",
        )?;
        let hosts = statement
            .query_map([ticket.0], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        Ok(hosts)
    }

    /// The hosts a `host_check.worktree_made` event names for `ticket`, and
    /// no receipt: a ticket from before the event has none, and a later
    /// check of it must still record one (t-1065).
    pub fn made_hosts(&self, ticket: TicketId) -> Result<Vec<String>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT DISTINCT json_extract(payload, '$.host') FROM events
             WHERE ticket_id = ?1 AND name = 'host_check.worktree_made'",
        )?;
        let hosts = statement
            .query_map([ticket.0], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        Ok(hosts)
    }

    /// The hosts that may still hold a checkout a host check of any ticket
    /// made: those [`Store::check_hosts`] reads, less each ticket's host an
    /// `after_merge.check_worktree_removed` names.
    pub fn all_check_hosts(&self) -> Result<Vec<String>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT DISTINCT host FROM check_worktrees_left INDEXED BY check_worktrees_left_made
             WHERE made = 1 ORDER BY host",
        )?;
        let hosts = statement
            .query_map([], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        Ok(hosts)
    }

    /// The closed tickets a host check made a checkout of on `host`, as
    /// [`Store::check_hosts`] reads them and no `after_merge.check_worktree_removed`
    /// for `host` says are gone, oldest first, each with its repo.
    pub fn closed_checked_on(&self, host: &str) -> Result<Vec<(TicketId, String)>, StoreError> {
        self.closed_left_on(host, true)
    }

    /// The closed tickets of `repos` that ran a check job and that no
    /// `after_merge.check_worktree_removed` for `host` covers, oldest first,
    /// each with its repo, those of [`Store::closed_checked_on`] left out: a
    /// ticket from before `host_check.worktree_made`, whose host check may
    /// have left a checkout on `host` with no receipt to show it (t-1065).
    /// `repos` are those whose `host_checks` name `host` now. They are
    /// written down, and one repo's tickets are gone through once, when it
    /// first appears.
    pub fn closed_with_check_jobs_unswept_on(
        &self,
        host: &str,
        repos: &[&str],
    ) -> Result<Vec<(TicketId, String)>, StoreError> {
        self.watch_check_repos(host, repos)?;
        self.closed_left_on(host, false)
    }

    fn closed_left_on(
        &self,
        host: &str,
        made: bool,
    ) -> Result<Vec<(TicketId, String)>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT tickets.id, tickets.repo FROM check_worktrees_left AS left_on
             CROSS JOIN tickets ON tickets.id = left_on.ticket
             WHERE left_on.host = ?1 AND left_on.made = ?2 AND tickets.state = 'closed'
             ORDER BY left_on.ticket",
        )?;
        let tickets = statement
            .query_map(params![host, made], |row| {
                Ok((TicketId(row.get(0)?), row.get(1)?))
            })?
            .collect::<Result<_, _>>()?;
        Ok(tickets)
    }

    /// Make `repos` the ones watched for `host`; writes nothing when they
    /// already are.
    fn watch_check_repos(&self, host: &str, repos: &[&str]) -> Result<(), StoreError> {
        let wanted: BTreeSet<&str> = repos.iter().copied().collect();
        let watched: BTreeSet<String> = self
            .conn
            .prepare("SELECT repo FROM check_sweep_repos WHERE host = ?1")?
            .query_map([host], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        if watched
            .iter()
            .map(String::as_str)
            .eq(wanted.iter().copied())
        {
            return Ok(());
        }
        self.joined(|| {
            for repo in watched
                .iter()
                .filter(|repo| !wanted.contains(repo.as_str()))
            {
                self.conn.execute(
                    "DELETE FROM check_sweep_repos WHERE host = ?1 AND repo = ?2",
                    [host, repo],
                )?;
                self.conn.execute(
                    "DELETE FROM check_worktrees_left WHERE host = ?1 AND made = 0
                       AND ticket IN (SELECT id FROM tickets WHERE repo = ?2)",
                    [host, repo],
                )?;
            }
            for repo in wanted.iter().filter(|repo| !watched.contains(**repo)) {
                // Another connection may have added it since the read above.
                self.conn.execute(
                    "INSERT OR IGNORE INTO check_sweep_repos (host, repo) VALUES (?1, ?2)",
                    [host, repo],
                )?;
                self.conn.execute(
                    "INSERT OR IGNORE INTO check_worktrees_left (host, made, ticket)
                     SELECT ?1, 0, tickets.id FROM tickets
                     WHERE tickets.repo = ?2
                       AND EXISTS (SELECT 1 FROM jobs JOIN runs ON runs.id = jobs.run_id
                         WHERE runs.ticket_id = tickets.id AND jobs.kind = 'check')
                       AND NOT EXISTS (SELECT 1 FROM check_worktrees_left AS made
                         WHERE made.host = ?1 AND made.made = 1 AND made.ticket = tickets.id)
                       AND NOT EXISTS (SELECT 1 FROM events
                         WHERE events.ticket_id = tickets.id
                           AND events.name = 'after_merge.check_worktree_removed'
                           AND json_extract(events.payload, '$.host') = ?1)",
                    [host, repo],
                )?;
            }
            Ok(())
        })
    }

    /// Delete the receipts `ticket`'s checks wrote, and return how many.
    pub fn forget_receipts(&self, ticket: TicketId) -> Result<usize, StoreError> {
        self.ticket(ticket)?;
        Ok(self.conn.execute(
            "DELETE FROM check_receipts WHERE job IN (
                 SELECT jobs.id FROM jobs JOIN runs ON runs.id = jobs.run_id
                 WHERE runs.ticket_id = ?1)",
            params![ticket.0],
        )?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testing::{store, ticket};
    use crate::values::runner::JobKind;
    use serde_json::json;

    const DAYS_3: Duration = Duration::from_secs(3 * 24 * 60 * 60);

    fn key(host: &str) -> ReceiptKey {
        ReceiptKey {
            repo: "example/widgets".to_string(),
            tree: "t1".to_string(),
            command_hash: command_hash(&["cargo test".to_string()]),
            tools: String::new(),
            host: host.to_string(),
        }
    }

    fn check_job(store: &Store, ticket: TicketId) -> JobId {
        let run = store.start_run(ticket, "a").unwrap();
        store.new_job(run, ticket, JobKind::Check).unwrap().id
    }

    #[test]
    fn a_receipt_answers_only_its_own_host_tree_and_command() {
        let (store, _) = store();
        let ticket = ticket(&store, "T", &[]).id;
        let job = check_job(&store, ticket);
        store.write_receipt(&key("a"), job).unwrap();
        assert_eq!(store.receipt(&key("a"), DAYS_3).unwrap(), Some(job));
        assert_eq!(store.receipt(&key("b"), DAYS_3).unwrap(), None);
        let other_tree = ReceiptKey {
            tree: "t2".to_string(),
            ..key("a")
        };
        assert_eq!(store.receipt(&other_tree, DAYS_3).unwrap(), None);
        let other_env = ReceiptKey {
            command_hash: command_hash(&["cargo test".to_string(), "CI=1".to_string()]),
            ..key("a")
        };
        assert_eq!(store.receipt(&other_env, DAYS_3).unwrap(), None);
        let other_tools = ReceiptKey {
            tools: "v2".to_string(),
            ..key("a")
        };
        assert_eq!(store.receipt(&other_tools, DAYS_3).unwrap(), None);
    }

    #[test]
    fn a_receipt_older_than_the_window_is_not_used() {
        let (store, clock) = store();
        let ticket = ticket(&store, "T", &[]).id;
        let job = check_job(&store, ticket);
        store.write_receipt(&key("a"), job).unwrap();
        clock.advance(DAYS_3);
        assert_eq!(store.receipt(&key("a"), DAYS_3).unwrap(), Some(job));
        clock.advance(Duration::from_millis(1));
        assert_eq!(store.receipt(&key("a"), DAYS_3).unwrap(), None);
    }

    #[test]
    fn the_command_hash_tells_apart_lists_that_join_alike() {
        let one = command_hash(&["ab".to_string(), "c".to_string()]);
        let two = command_hash(&["a".to_string(), "bc".to_string()]);
        assert_ne!(one, two);
        assert_eq!(one.len(), 64);
    }

    #[test]
    fn forget_deletes_the_ticket_s_receipts_and_no_other_s() {
        let (store, _) = store();
        let first = ticket(&store, "T", &[]).id;
        let second = ticket(&store, "U", &[]).id;
        store
            .write_receipt(&key("a"), check_job(&store, first))
            .unwrap();
        let kept = check_job(&store, second);
        store.write_receipt(&key("b"), kept).unwrap();
        assert_eq!(store.forget_receipts(first).unwrap(), 1);
        assert_eq!(store.receipt(&key("a"), DAYS_3).unwrap(), None);
        assert_eq!(store.receipt(&key("b"), DAYS_3).unwrap(), Some(kept));
        assert_eq!(store.forget_receipts(first).unwrap(), 0);
    }

    #[test]
    fn check_hosts_lists_each_host_a_ticket_s_checks_passed_on_once() {
        let (store, _) = store();
        let first = ticket(&store, "T", &[]).id;
        let second = ticket(&store, "U", &[]).id;
        let job = check_job(&store, first);
        store.write_receipt(&key("mac"), job).unwrap();
        let other_tree = ReceiptKey {
            tree: "t2".to_string(),
            ..key("mac")
        };
        store.write_receipt(&other_tree, job).unwrap();
        store.write_receipt(&key("box"), job).unwrap();
        store
            .write_receipt(&key("other"), check_job(&store, second))
            .unwrap();
        assert_eq!(store.check_hosts(first).unwrap(), ["box", "mac"]);
    }

    #[test]
    fn a_checkout_event_names_its_host_with_no_receipt() {
        let (store, _) = store();
        let ticket = ticket(&store, "T", &[]).id;
        store
            .append_event(
                ticket,
                "host_check.worktree_made",
                &serde_json::json!({"host": "mac"}),
            )
            .unwrap();
        assert_eq!(store.check_hosts(ticket).unwrap(), ["mac"]);
        assert_eq!(store.all_check_hosts().unwrap(), ["mac"]);
        assert!(store.closed_checked_on("mac").unwrap().is_empty());
        store.close_ticket(ticket).unwrap();
        assert_eq!(
            store.closed_checked_on("mac").unwrap(),
            [(ticket, "example/widgets".to_string())]
        );
    }

    #[test]
    fn closed_checked_on_names_only_closed_tickets_checked_on_the_host() {
        let (store, _) = store();
        let closed = ticket(&store, "T", &[]).id;
        let open = ticket(&store, "U", &[]).id;
        let elsewhere = ticket(&store, "V", &[]).id;
        store
            .write_receipt(&key("mac"), check_job(&store, closed))
            .unwrap();
        store
            .write_receipt(&key("mac"), check_job(&store, open))
            .unwrap();
        store
            .write_receipt(&key("box"), check_job(&store, elsewhere))
            .unwrap();
        store.close_ticket(closed).unwrap();
        store.close_ticket(elsewhere).unwrap();
        assert_eq!(
            store.closed_checked_on("mac").unwrap(),
            [(closed, "example/widgets".to_string())]
        );
    }

    #[test]
    fn a_removal_event_takes_a_ticket_out_of_both_sweep_lists() {
        let (store, _) = store();
        let old = ticket(&store, "Old", &[]).id;
        check_job(&store, old);
        let plain = ticket(&store, "Plain", &[]).id;
        let made = ticket(&store, "Made", &[]).id;
        store
            .append_event(made, "host_check.worktree_made", &json!({"host": "mac"}))
            .unwrap();
        for id in [old, plain, made] {
            store.close_ticket(id).unwrap();
        }
        // A check job with no receipt and no event is a legacy candidate;
        // a ticket that ran none is not; `made_hosts` reads events only.
        let legacy = store
            .closed_with_check_jobs_unswept_on("mac", &["example/widgets"])
            .unwrap();
        assert_eq!(legacy, [(old, "example/widgets".to_string())]);
        assert!(store.made_hosts(old).unwrap().is_empty());
        assert_eq!(store.made_hosts(made).unwrap(), ["mac"]);
        assert_eq!(
            store.closed_checked_on("mac").unwrap(),
            [(made, "example/widgets".to_string())]
        );

        let removed = json!({"host": "mac"});
        for id in [old, made] {
            store
                .append_event(id, "after_merge.check_worktree_removed", &removed)
                .unwrap();
        }
        assert!(
            store
                .closed_with_check_jobs_unswept_on("mac", &["example/widgets"])
                .unwrap()
                .is_empty()
        );
        assert!(store.closed_checked_on("mac").unwrap().is_empty());
    }

    /// A repo that starts or stops naming a host changes which old check jobs
    /// the host is swept for, as does a receipt forgotten.
    #[test]
    fn the_sweep_lists_follow_the_repos_that_name_the_host_and_forgotten_receipts() {
        let (store, _) = store();
        let old = ticket(&store, "Old", &[]).id;
        check_job(&store, old);
        store.close_ticket(old).unwrap();
        let unswept = |repos: &[&str]| -> Vec<TicketId> {
            let found = store.closed_with_check_jobs_unswept_on("mac", repos);
            found.unwrap().into_iter().map(|row| row.0).collect()
        };
        assert!(unswept(&[]).is_empty());
        assert_eq!(unswept(&["example/widgets"]), [old]);
        assert!(unswept(&["example/other"]).is_empty());
        assert_eq!(unswept(&["example/widgets"]), [old]);

        let job = check_job(&store, old);
        store.write_receipt(&key("mac"), job).unwrap();
        assert!(unswept(&["example/widgets"]).is_empty());
        assert_eq!(store.closed_checked_on("mac").unwrap().len(), 1);
        store
            .conn
            .execute("DELETE FROM check_receipts", [])
            .unwrap();
        assert!(store.closed_checked_on("mac").unwrap().is_empty());
        assert_eq!(unswept(&["example/widgets"]), [old]);
    }

    /// The dispatcher asks on every tick, so the cost is the checkouts made,
    /// not every event of every ticket (t-1748).
    #[test]
    fn asking_for_every_check_host_reads_no_other_event() {
        let (mut store, _clock) = store();
        let t = ticket(&store, "a", &[]).id;
        // Only the checkout lookup is under test; unrelated events need no
        // append-side effects. Keep the checkout itself on the real path.
        store
            .conn
            .execute(
                "WITH RECURSIVE n(x) AS (VALUES(0) UNION ALL SELECT x + 1 FROM n WHERE x < 4999)
             INSERT INTO events (ticket_id, name, payload, at)
             SELECT ?1, 'other', json_object('n', x), ?2 FROM n",
                rusqlite::params![t.0, store.now().0],
            )
            .unwrap();
        store
            .append_event(t, "host_check.worktree_made", &json!({"host": "mac"}))
            .unwrap();
        let work = crate::store::testing::count_work(&mut store);
        let before = work.taken().1;
        assert_eq!(store.all_check_hosts().unwrap(), ["mac"]);
        let steps = work.taken().1 - before;
        assert!(steps <= 2, "{steps}k steps for one checkout");
    }
}
