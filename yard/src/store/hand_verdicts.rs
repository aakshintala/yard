//! The `yard/ci` verdicts yardd posts on open PRs no ticket owns
//! (`docs/design/ci-throughput.md`, section 1, "Which PRs get `yard/ci`"):
//! the newest one on each PR, so a later pass on the same runs reads no
//! artifact again and posts only a change.
//!
//! Holds: `hand_verdict`, `record_hand_verdict`, `forget_hand_verdicts`, and
//! `ticket_branch`, which tells a ticket's PR from a hand PR.
//!
//! Edit it for: Where a ticket-less verdict is kept.

use rusqlite::{OptionalExtension, params};
use serde_json::Value;

use super::{Store, StoreError};
use crate::values::ids::PrNumber;

impl Store {
    /// The last verdict posted on `pr` of `repo`, with the head it was on.
    pub(crate) fn hand_verdict(
        &self,
        repo: &str,
        pr: PrNumber,
    ) -> Result<Option<(String, Value)>, StoreError> {
        let row: Option<(String, String)> = self
            .conn
            .query_row(
                "SELECT head, payload FROM hand_verdicts WHERE repo = ?1 AND pr = ?2",
                params![repo, pr.0],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        match row {
            Some((head, payload)) => Ok(Some((head, serde_json::from_str(&payload)?))),
            None => Ok(None),
        }
    }

    /// Keep `payload`, posted on `head`, as `pr`'s last verdict.
    pub(crate) fn record_hand_verdict(
        &self,
        repo: &str,
        pr: PrNumber,
        head: &str,
        payload: &Value,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO hand_verdicts (repo, pr, head, payload, posted_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (repo, pr) DO UPDATE SET head = ?3, payload = ?4, posted_at = ?5",
            params![repo, pr.0, head, payload.to_string(), self.now().0],
        )?;
        Ok(())
    }

    /// Forget the verdicts of `repo`'s PRs not in `open`.
    pub(crate) fn forget_hand_verdicts(
        &self,
        repo: &str,
        open: &[PrNumber],
    ) -> Result<(), StoreError> {
        let kept: Vec<i64> = open.iter().map(|pr| pr.0).collect();
        let kept = serde_json::to_string(&kept)?;
        self.conn.execute(
            "DELETE FROM hand_verdicts WHERE repo = ?1
             AND pr NOT IN (SELECT value FROM json_each(?2))",
            params![repo, kept],
        )?;
        Ok(())
    }

    /// Whether `branch` of `repo` is an open ticket's: the branch it was
    /// imported with, or `yard/t-<id>`. Its PR's verdict is the ticket's.
    pub(crate) fn ticket_branch(&self, repo: &str, branch: &str) -> Result<bool, StoreError> {
        let found: bool = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM tickets WHERE repo = ?1 AND state = 'open'
             AND (branch = ?2 OR 'yard/t-' || id = ?2))",
            params![repo, branch],
            |row| row.get(0),
        )?;
        Ok(found)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::store::testing::{store, ticket};

    #[test]
    fn a_hand_verdict_is_kept_per_pr_and_goes_when_its_pr_closes() {
        let (store, _) = store();

        store
            .record_hand_verdict("r", PrNumber(5), "aaa", &json!({"state": "failure"}))
            .unwrap();
        store
            .record_hand_verdict("r", PrNumber(5), "bbb", &json!({"state": "success"}))
            .unwrap();
        store
            .record_hand_verdict("r", PrNumber(6), "ccc", &json!({"state": "success"}))
            .unwrap();

        let (head, payload) = store.hand_verdict("r", PrNumber(5)).unwrap().unwrap();
        assert_eq!(head, "bbb");
        assert_eq!(payload["state"], "success");
        store.forget_hand_verdicts("r", &[PrNumber(6)]).unwrap();
        assert!(store.hand_verdict("r", PrNumber(5)).unwrap().is_none());
        assert!(store.hand_verdict("r", PrNumber(6)).unwrap().is_some());
    }

    #[test]
    fn an_open_ticket_s_branch_is_the_ticket_s_and_any_other_is_not() {
        let (store, _) = store();
        let made = ticket(&store, "a ticket", &[]);
        let repo = made.repo.clone();

        assert!(
            store
                .ticket_branch(&repo, &format!("yard/{}", made.id))
                .unwrap()
        );
        assert!(!store.ticket_branch(&repo, "docs/ci-throughput").unwrap());
        assert!(
            !store
                .ticket_branch("other/repo", &format!("yard/{}", made.id))
                .unwrap()
        );
    }
}
