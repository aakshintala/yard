//! Review trust (identities.md ticket 6, migration step 7). Before
//! `yard review trust-on` every `review.done` and `verify.done` counts as
//! today. After it, only those whose actor is the review worker,
//! [`REVIEW_WORKER`], count: the conductor reviews again a head whose
//! records came from anyone else, and `yard/review` is posted only from
//! the review worker's records.

use rusqlite::{OptionalExtension, params};
use serde_json::Value;

use super::{EventRow, Store, StoreError};
use crate::types::{JobId, TicketId, Timestamp};

/// The review worker's identity: the actor of every record that counts once
/// trust is on.
pub const REVIEW_WORKER: &str = "worker:review";

/// The records only the review worker writes once trust is on.
pub const REVIEW_RECORDS: [&str; 2] = ["review.done", "verify.done"];

/// Whether `name` is a review record: `review.done` or `verify.done`.
pub fn is_review_record(name: &str) -> bool {
    REVIEW_RECORDS.contains(&name)
}

/// The actor written on a review record's payload, as `by`; `None` on a
/// record the conductor wrote in process, before trust.
pub fn record_actor(payload: &Value) -> Option<&str> {
    payload.get("by").and_then(Value::as_str)
}

/// Whether a review record may be written with actor `by`. The conductor's
/// own records carry none; the review worker's carry [`REVIEW_WORKER`];
/// admin's is written with its real actor and never counts. A lane, a
/// lane-host worker, a role or anyone else is refused (D-63-1, item 4).
pub fn may_write_review_record(by: Option<&str>) -> Result<(), String> {
    match by {
        None | Some(REVIEW_WORKER) | Some("admin") => Ok(()),
        Some(other) => Err(format!(
            "{other} may not append a review or verify record: only {REVIEW_WORKER} does"
        )),
    }
}

/// `rows` as the conductor counts them: with trust on, a `review.done` or
/// `verify.done` whose actor is not [`REVIEW_WORKER`] is left out, so the
/// head it judged is reviewed again (D-63-1, item 3). With trust off, every
/// row.
pub fn counting(rows: Vec<EventRow>, trusted: bool) -> Vec<EventRow> {
    if !trusted {
        return rows;
    }
    rows.into_iter()
        .filter(|row| {
            !is_review_record(&row.name) || record_actor(&row.payload) == Some(REVIEW_WORKER)
        })
        .collect()
}

/// When review trust was turned on, and by whom.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trust {
    pub at: Timestamp,
    pub by: String,
}

impl Store {
    /// Whether `yard review trust-on` has run.
    pub fn review_trusted(&self) -> Result<bool, StoreError> {
        Ok(self.review_trust()?.is_some())
    }

    /// When and by whom review trust was turned on; `None` before.
    pub fn review_trust(&self) -> Result<Option<Trust>, StoreError> {
        Ok(self
            .conn
            .query_row("SELECT at, by FROM review_trust WHERE id = 1", [], |row| {
                Ok(Trust {
                    at: Timestamp(row.get(0)?),
                    by: row.get(1)?,
                })
            })
            .optional()?)
    }

    /// What in the store says the review worker existed before trust: any
    /// token, live or not, with its identity, or any event whose actor it
    /// is. `None` when there is none. None can be genuine before trust, so
    /// one means the store was written while jobs were admin.
    pub fn review_worker_traces(&self) -> Result<Option<String>, StoreError> {
        let token: Option<i64> = self
            .conn
            .query_row(
                "SELECT id FROM tokens WHERE identity = ?1 ORDER BY id LIMIT 1",
                [REVIEW_WORKER],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(id) = token {
            return Ok(Some(format!("token {id} has the identity {REVIEW_WORKER}")));
        }
        let event: Option<(i64, i64, String)> = self
            .conn
            .query_row(
                "SELECT seq, ticket_id, name FROM events
                 WHERE json_extract(payload, '$.by') = ?1 ORDER BY seq LIMIT 1",
                [REVIEW_WORKER],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        Ok(event.map(|(seq, ticket, name)| {
            format!(
                "event {seq} ({name}) on {} has the actor {REVIEW_WORKER}",
                TicketId(ticket)
            )
        }))
    }

    /// Whether yardd has sent the review worker a job of a ticket of `repo`
    /// that has not ended: the launch record a `gh-token` request by
    /// [`REVIEW_WORKER`] is checked against (D-63-1, item 5). A job's row
    /// is marked ([`Store::mark_review_sent`]) as its launch goes out, so a
    /// row reserved but not sent, or a review that ran on a lane host before
    /// trust, does not count.
    pub fn review_launched(&self, repo: &str) -> Result<bool, StoreError> {
        if !self.review_trusted()? {
            return Ok(false);
        }
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM jobs
               JOIN runs ON runs.id = jobs.run_id
               JOIN tickets ON tickets.id = runs.ticket_id
             WHERE tickets.repo = ?1 AND jobs.state IS NULL AND jobs.review_sent = 1)",
            [repo],
            |row| row.get(0),
        )?)
    }

    /// Record that the launch of the job under `key` is being sent to the
    /// review worker. Done before the launch goes out: the worker may ask
    /// for its fetch token before the launch call returns. The sender clears
    /// it ([`Store::clear_review_sent`]) when the launch does not go out.
    pub fn mark_review_sent(&self, key: &str) -> Result<(), StoreError> {
        self.conn
            .execute("UPDATE jobs SET review_sent = 1 WHERE key = ?1", [key])?;
        Ok(())
    }

    /// Undo [`Store::mark_review_sent`] for the job under `key`: its launch
    /// did not go out.
    pub fn clear_review_sent(&self, key: &str) -> Result<(), StoreError> {
        self.conn
            .execute("UPDATE jobs SET review_sent = 0 WHERE key = ?1", [key])?;
        Ok(())
    }

    /// Whether the job `job` was sent to the review worker.
    pub fn job_review_sent(&self, job: JobId) -> Result<bool, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT review_sent = 1 FROM jobs WHERE id = ?1",
                [job.0],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(false))
    }

    /// Whether the job under `key` was sent to the review worker.
    pub fn review_sent(&self, key: &str) -> Result<bool, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT review_sent = 1 FROM jobs WHERE key = ?1",
                [key],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(false))
    }

    /// Turn review trust on, as `by`, once: refused, writing nothing, when
    /// it is on already or the store holds a trace of the review worker
    /// ([`Store::review_worker_traces`]). The check and the write are one
    /// transaction, with an `audit` row.
    pub fn trust_reviews(&self, by: &str) -> Result<Trust, StoreError> {
        let tx = self.transaction()?;
        let refuse = |reason: String| StoreError::Refused {
            ticket: TicketId(0),
            reason,
        };
        if let Some(trust) = self.review_trust()? {
            return Err(refuse(format!(
                "review trust is on already: {} turned it on at {}",
                trust.by, trust.at.0
            )));
        }
        if let Some(trace) = self.review_worker_traces()? {
            return Err(refuse(format!(
                "the store already holds a trace of {REVIEW_WORKER}, which none can be before \
                 trust: {trace}. It was written while jobs were admin; read it before going on"
            )));
        }
        let at = self.now();
        self.conn.execute(
            "INSERT INTO review_trust (id, at, by) VALUES (1, ?1, ?2)",
            params![at.0, by],
        )?;
        self.conn.execute(
            "INSERT INTO audit (actor, action, subject, at) VALUES (?1, ?2, ?3, ?4)",
            params![by, "review.trust_on", REVIEW_WORKER, at.0],
        )?;
        tx.commit()?;
        Ok(Trust {
            at,
            by: by.to_string(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::NewToken;
    use crate::store::testing::{store, ticket};
    use serde_json::json;

    #[test]
    fn trust_turns_on_once_and_is_refused_after() {
        let (store, _clock) = store();
        assert!(!store.review_trusted().unwrap());
        let trust = store.trust_reviews("admin").unwrap();
        assert_eq!(trust.by, "admin");
        assert!(store.review_trusted().unwrap());
        let again = store.trust_reviews("admin").unwrap_err();
        assert!(again.to_string().contains("on already"), "{again}");
    }

    #[test]
    fn trust_is_refused_while_the_store_holds_a_review_worker_token() {
        let (store, _clock) = store();
        let new = NewToken {
            identity: REVIEW_WORKER.to_string(),
            hash: "hash-of-review".to_string(),
            scope: json!({"review": true}),
            bind_uid: None,
            ticket: None,
            claim_gen: None,
            expires_at: None,
        };
        store.issue_token(&new, "admin").unwrap();
        let error = store.trust_reviews("admin").unwrap_err();
        assert!(error.to_string().contains("token"), "{error}");
        assert!(!store.review_trusted().unwrap());
    }

    #[test]
    fn trust_is_refused_while_the_store_holds_a_review_worker_event() {
        let (store, _clock) = store();
        let id = ticket(&store, "t", &[]).id;
        let payload =
            json!({"job": 1, "review": 1, "commit": "c1", "findings": [], "by": REVIEW_WORKER});
        store.append_event(id, "review.done", &payload).unwrap();
        let error = store.trust_reviews("admin").unwrap_err();
        assert!(error.to_string().contains("review.done"), "{error}");
        assert!(!store.review_trusted().unwrap());
    }

    #[test]
    fn a_review_record_from_a_lane_a_worker_or_a_role_is_refused() {
        let (store, _clock) = store();
        let id = ticket(&store, "t", &[]).id;
        for by in ["lane:t-1", "worker:box", "surveyor", "uid:1001"] {
            let payload = json!({"job": 1, "commit": "c1", "open": [], "by": by});
            let error = store.append_event(id, "verify.done", &payload).unwrap_err();
            assert!(
                error.to_string().contains("only worker:review"),
                "{by}: {error}"
            );
        }
        assert!(store.events(id).unwrap().is_empty());
        for by in [REVIEW_WORKER, "admin"] {
            let payload = json!({"job": 1, "commit": "c1", "open": [], "by": by});
            store.append_event(id, "verify.done", &payload).unwrap();
        }
    }

    #[test]
    fn a_job_is_the_review_workers_only_once_its_launch_is_marked_sent() {
        use crate::ports::job_runner::JobKind;
        let (store, _clock) = store();
        let id = ticket(&store, "t", &[]).id;
        let repo = store.ticket(id).unwrap().repo;
        let run = store.start_run(id, "lane-host").unwrap();
        // Run on a lane host before trust: not the review worker's.
        let lane = store.new_job(run, id, JobKind::Review).unwrap();
        store.trust_reviews("admin").unwrap();
        assert!(!store.review_launched(&repo).unwrap());
        // Reserved, as the conductor does before it launches: still not.
        let reserved = store.new_job(run, id, JobKind::Verify).unwrap();
        assert!(!store.review_launched(&repo).unwrap());
        store.mark_review_sent(&reserved.key).unwrap();
        assert!(store.review_launched(&repo).unwrap());
        assert!(store.review_sent(&reserved.key).unwrap());
        assert!(!store.review_sent(&lane.key).unwrap());
        assert!(store.job_review_sent(reserved.id).unwrap());
        assert!(!store.job_review_sent(lane.id).unwrap());
        assert!(!store.review_launched("example/other").unwrap());
        store
            .finish_job(
                reserved.id,
                crate::ports::job_runner::JobState::Succeeded,
                "",
                None,
            )
            .unwrap();
        assert!(!store.review_launched(&repo).unwrap());
    }

    /// D-63-6: the mark is set before the launch goes out, so it never
    /// authorizes on its own. Before `trust-on`, a marked row gets no token.
    #[test]
    fn a_marked_launch_authorizes_nothing_before_trust_on() {
        use crate::ports::job_runner::JobKind;
        let (store, _clock) = store();
        let id = ticket(&store, "t", &[]).id;
        let repo = store.ticket(id).unwrap().repo;
        let run = store.start_run(id, "lane-host").unwrap();
        let job = store.new_job(run, id, JobKind::Review).unwrap();
        store.mark_review_sent(&job.key).unwrap();
        assert!(!store.review_launched(&repo).unwrap());
        store.trust_reviews("admin").unwrap();
        assert!(store.review_launched(&repo).unwrap());
    }

    #[test]
    fn with_trust_on_only_the_review_workers_records_count() {
        let row = |name: &str, payload: Value| EventRow {
            seq: 1,
            ticket: TicketId(1),
            name: name.to_string(),
            payload,
            at: Timestamp(0),
        };
        let rows = vec![
            row("ci.passed", json!({"commit": "c1"})),
            row("review.done", json!({"commit": "c1"})),
            row("review.done", json!({"commit": "c1", "by": "admin"})),
            row("verify.done", json!({"commit": "c1", "by": REVIEW_WORKER})),
        ];
        assert_eq!(counting(rows.clone(), false), rows);
        let names: Vec<_> = counting(rows, true)
            .into_iter()
            .map(|row| (row.name, record_actor(&row.payload).map(str::to_string)))
            .collect();
        assert_eq!(
            names,
            [
                ("ci.passed".to_string(), None),
                ("verify.done".to_string(), Some(REVIEW_WORKER.to_string()))
            ]
        );
    }
}
