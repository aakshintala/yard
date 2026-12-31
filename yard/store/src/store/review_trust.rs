//! Review trust (identities.md ticket 6, migration step 7, and the
//! amendment of 2026-12-06, ticket 21). Before `yard review trust-on` every
//! `review.done` and `verify.done` counts as today. After it, one counts only
//! when its actor is the review worker, [`REVIEW_WORKER`], its job has a
//! receipt, and the head it names is the receipt's: the conductor reviews
//! again a head whose records are anything else, and `yard/review` is
//! posted only from counted records.
//!
//! A receipt is written only by the handler of the review worker's own
//! answer (`started`, `find` or `result`) on its connection, when the
//! answer's nonce and head are the job row's ([`Store::record_receipt`]).
//! Nothing written at the send grants anything: the nonce on the row is a
//! question the answer must match.

use std::collections::HashMap;

use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};

use super::{EventRow, Store, StoreError};
use crate::values::ids::{CommitSha, FindingId, JobId, TicketId, Timestamp};

pub use crate::values::ticket::{
    REVIEW_ASKED_AGAIN, REVIEW_PASS_FENCED, REVIEW_RECEIPT, REVIEW_RECEIPT_REFUSED, is_review_note,
};

/// Whether a job of the kind stored as `kind` is one the review worker runs:
/// a review, a behaviour review or a verify.
fn review_kind(kind: &str) -> bool {
    matches!(kind, "review" | "review-behaviour" | "verify")
}

/// The review worker's answer a receipt is written from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReceiptAnswer {
    Started,
    Find,
    Result,
}

impl ReceiptAnswer {
    pub fn word(self) -> &'static str {
        match self {
            ReceiptAnswer::Started => "started",
            ReceiptAnswer::Find => "find",
            ReceiptAnswer::Result => "result",
        }
    }
}

/// What the review worker said of a job: its key, and the nonce and head
/// of the order its job dir keeps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewAnswer {
    pub key: String,
    pub nonce: String,
    pub head: String,
}

/// A job's receipt, as `review_receipts` holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Receipt {
    pub job: JobId,
    pub key: String,
    pub ticket: TicketId,
    pub repo: String,
    pub head: CommitSha,
    pub connection: String,
    pub answer: String,
    pub at: Timestamp,
}

/// 16 random bytes, in hex: the nonce of one launch to the review worker.
fn new_nonce() -> Result<String, StoreError> {
    use ring::rand::SecureRandom;
    let mut bytes = [0_u8; 16];
    ring::rand::SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| StoreError::Refused {
            ticket: TicketId(0),
            reason: "the system gave no random bytes for a review nonce".to_string(),
        })?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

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

    /// The review trust counter: 0 until `yard review trust-on`, which
    /// raises it in the transaction that writes the switch.
    pub fn review_epoch(&self) -> Result<i64, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT epoch FROM review_trust_epoch WHERE id = 1",
                [],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(0))
    }

    /// Make the nonce of a launch of the job under `key` to the review
    /// worker, and keep it on the job's row with `head`, the head the order
    /// names. Written just before the launch goes out, never before a `find`
    /// that may answer for an earlier launch: an answer is matched against
    /// the nonce of the newest order. It authorizes nothing.
    pub fn order_review(&self, key: &str, head: &CommitSha) -> Result<String, StoreError> {
        let nonce = new_nonce()?;
        let changed = self.conn.execute(
            "UPDATE jobs SET review_nonce = ?2, review_head = ?3 WHERE key = ?1",
            params![key, nonce, head.0],
        )?;
        if changed == 0 {
            return Err(StoreError::Refused {
                ticket: TicketId(0),
                reason: format!("no job is recorded under {key}"),
            });
        }
        Ok(nonce)
    }

    /// Whether the job under `key` was ordered from the review worker: its
    /// row carries a launch's nonce. Where the job runs, for routing its
    /// calls; never a grant.
    pub fn to_review_worker(&self, key: &str) -> Result<bool, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT review_nonce IS NOT NULL FROM jobs WHERE key = ?1",
                [key],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(false))
    }

    /// The nonce and head of the newest order of the job under `key` to the
    /// review worker, as its row keeps them; `None` when it was never
    /// ordered there. What an answer is matched against; never a grant.
    #[cfg(any(test, feature = "test-support"))]
    pub fn review_order_of(&self, key: &str) -> Result<Option<(String, String)>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT review_nonce, review_head FROM jobs
                 WHERE key = ?1 AND review_nonce IS NOT NULL",
                [key],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?)
    }

    /// [`Store::to_review_worker`] by the job's id.
    pub fn job_to_review_worker(&self, job: JobId) -> Result<bool, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT review_nonce IS NOT NULL FROM jobs WHERE id = ?1",
                [job.0],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(false))
    }

    /// Write the receipt the review worker's `answer` to a `started`,
    /// `find` or `result` gives, on the connection `connection`, which the
    /// caller has resolved to [`REVIEW_WORKER`]. `Ok(Err(why))` writes none:
    /// no job is recorded under the key, its kind is not one the review
    /// worker runs, `yardd` has recorded its end, it was never ordered from
    /// the review worker, or the nonce or head is not the row's (an answer
    /// for an earlier order or an earlier head). A `started` that writes none
    /// is recorded as [`REVIEW_RECEIPT_REFUSED`] on the key's ticket, when
    /// there is one. A receipt already written stands; one more answer for it
    /// changes nothing.
    pub fn record_receipt(
        &self,
        answer: &ReviewAnswer,
        how: ReceiptAnswer,
        connection: &str,
        call: u64,
    ) -> Result<Result<Receipt, String>, StoreError> {
        let tx = self.transaction()?;
        let checked = self.check_answer(answer)?;
        let receipt = match checked {
            Err(why) => {
                if how == ReceiptAnswer::Started {
                    self.refuse_receipt(&answer.key, call, &why)?;
                }
                tx.commit()?;
                return Ok(Err(why));
            }
            Ok(receipt) => receipt,
        };
        if self.review_receipt(receipt.job)?.is_none() {
            let at = self.now();
            self.conn.execute(
                "INSERT INTO review_receipts
                   (job_id, key, ticket_id, repo, head, connection, answer, at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    receipt.job.0,
                    receipt.key,
                    receipt.ticket.0,
                    receipt.repo,
                    receipt.head.0,
                    connection,
                    how.word(),
                    at.0
                ],
            )?;
            let payload =
                json!({"job": receipt.job.0, "repo": receipt.repo, "head": receipt.head.0});
            self.append_event(receipt.ticket, REVIEW_RECEIPT, &payload)?;
        }
        let written = self.review_receipt(receipt.job)?;
        tx.commit()?;
        Ok(written.ok_or_else(|| "the receipt was not written".to_string()))
    }

    /// Record that a `started` from the review worker for the job under
    /// `key`, answering call `call`, wrote no receipt, and `why`: as
    /// [`REVIEW_RECEIPT_REFUSED`] on the key's ticket when there is one.
    pub fn refuse_receipt(&self, key: &str, call: u64, why: &str) -> Result<(), StoreError> {
        let ticket = crate::values::job_key::key_ticket(key)
            .and_then(|ticket| ticket.parse::<TicketId>().ok())
            .filter(|ticket| self.ticket(*ticket).is_ok());
        if let Some(ticket) = ticket {
            let payload = json!({"id": call, "key": key, "why": why});
            self.append_event(ticket, REVIEW_RECEIPT_REFUSED, &payload)?;
        } else {
            // A key that names no ticket has no record to write to: the
            // refusal goes to the audit log.
            self.conn.execute(
                "INSERT INTO audit (actor, action, subject, at) VALUES (?1, ?2, ?3, ?4)",
                params![
                    REVIEW_WORKER,
                    REVIEW_RECEIPT_REFUSED,
                    format!("{key}: {why}"),
                    self.now().0
                ],
            )?;
        }
        Ok(())
    }

    /// The receipt `answer` would give, or why it gives none.
    fn check_answer(&self, answer: &ReviewAnswer) -> Result<Result<Receipt, String>, StoreError> {
        type Row = (
            i64,
            i64,
            String,
            Option<String>,
            Option<String>,
            Option<String>,
            String,
        );
        let row: Option<Row> = self
            .conn
            .query_row(
                "SELECT jobs.id, runs.ticket_id, jobs.kind, jobs.state, jobs.review_nonce,
                        jobs.review_head, tickets.repo
                 FROM jobs JOIN runs ON runs.id = jobs.run_id
                   JOIN tickets ON tickets.id = runs.ticket_id
                 WHERE jobs.key = ?1",
                [&answer.key],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                    ))
                },
            )
            .optional()?;
        let Some((job, ticket, kind, state, nonce, head, repo)) = row else {
            return Ok(Err(format!("yardd ordered no job {}", answer.key)));
        };
        let refuse = |why: &str| Ok(Err(format!("{}: {why}", answer.key)));
        if !review_kind(&kind) {
            return refuse(&format!("a {kind} job is not the review worker's"));
        }
        if state.is_some() {
            return refuse("yardd has recorded its end");
        }
        let (Some(nonce), Some(head)) = (nonce, head) else {
            return refuse("yardd never ordered it from the review worker");
        };
        if nonce != answer.nonce {
            return refuse("the answer is for another order");
        }
        if head != answer.head {
            return refuse(&format!(
                "the answer names head {}, and the order {head}",
                answer.head
            ));
        }
        Ok(Ok(Receipt {
            job: JobId(job),
            key: answer.key.clone(),
            ticket: TicketId(ticket),
            repo,
            head: CommitSha(head),
            connection: String::new(),
            answer: String::new(),
            at: Timestamp(0),
        }))
    }

    /// The receipt of `job`, if one was written.
    pub fn review_receipt(&self, job: JobId) -> Result<Option<Receipt>, StoreError> {
        self.receipt_where("job_id = ?1", job.0)
    }

    /// The receipt of the job under `key`, if one was written.
    pub fn review_receipt_of(&self, key: &str) -> Result<Option<Receipt>, StoreError> {
        self.receipt_where("key = ?1", key)
    }

    fn receipt_where(
        &self,
        filter: &str,
        bound: impl rusqlite::ToSql,
    ) -> Result<Option<Receipt>, StoreError> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT job_id, key, ticket_id, repo, head, connection, answer, at
                     FROM review_receipts WHERE {filter}"
                ),
                [bound],
                |row| {
                    Ok(Receipt {
                        job: JobId(row.get(0)?),
                        key: row.get(1)?,
                        ticket: TicketId(row.get(2)?),
                        repo: row.get(3)?,
                        head: CommitSha(row.get(4)?),
                        connection: row.get(5)?,
                        answer: row.get(6)?,
                        at: Timestamp(row.get(7)?),
                    })
                },
            )
            .optional()?)
    }

    /// Whether a `gh-token` for `repo` may go to [`REVIEW_WORKER`] for the
    /// job under `job`: only with review trust on, when the request names a
    /// job, the job has a receipt, `yardd` has not recorded its end, and the
    /// repo is the receipt's (identities.md, the amendment of 2026-12-06).
    /// `Err(why)` otherwise. Reads no column written at the send.
    pub fn review_grant(
        &self,
        repo: &str,
        job: Option<&str>,
    ) -> Result<Result<(), String>, StoreError> {
        if !self.review_trusted()? {
            return Ok(Err("review trust is off".to_string()));
        }
        let Some(key) = job else {
            return Ok(Err("the request names no job".to_string()));
        };
        let Some(receipt) = self.review_receipt_of(key)? else {
            return Ok(Err(format!("job {key} has no receipt")));
        };
        let ended: Option<bool> = self
            .conn
            .query_row(
                "SELECT state IS NOT NULL FROM jobs WHERE id = ?1",
                [receipt.job.0],
                |row| row.get(0),
            )
            .optional()?;
        if ended != Some(false) {
            return Ok(Err(format!("job {key} has ended")));
        }
        if receipt.repo != repo {
            return Ok(Err(format!("job {key} is of {}, not {repo}", receipt.repo)));
        }
        Ok(Ok(()))
    }

    /// `rows` as the conductor counts them. With trust off, every row. With
    /// it on, a `review.done` or `verify.done` counts only when its actor is
    /// [`REVIEW_WORKER`], its job has a receipt, the head it names is the
    /// receipt's, and no [`REVIEW_ASKED_AGAIN`] on that head follows it. One
    /// left out is kept in the store with its real actor; the head it judged
    /// is reviewed again (D-63-1, item 3).
    pub fn counting(&self, rows: Vec<EventRow>) -> Result<Vec<EventRow>, StoreError> {
        if !self.review_trusted()? {
            return Ok(rows);
        }
        // The newest asking-again on each head.
        let mut asked: HashMap<String, i64> = HashMap::new();
        for row in &rows {
            if row.name == REVIEW_ASKED_AGAIN
                && let Some(commit) = row.payload.get("commit").and_then(Value::as_str)
            {
                asked.insert(commit.to_string(), row.seq);
            }
        }
        let mut kept = Vec::with_capacity(rows.len());
        for row in rows {
            if !is_review_record(&row.name) || self.counts(&row, &asked)? {
                kept.push(row);
            }
        }
        Ok(kept)
    }

    /// The verifies of `ticket` that count, as [`Store::counting`] says, and
    /// left `finding` open: each one's sequence and job, newest first. The
    /// rule runs in the query, so no event is loaded.
    pub fn verifies_keeping(
        &self,
        ticket: TicketId,
        finding: FindingId,
    ) -> Result<Vec<(i64, JobId)>, StoreError> {
        let mut statement = self.conn.prepare_cached(
            "SELECT v.seq, json_extract(v.payload, '$.job')
             FROM events v INDEXED BY events_ticket_name
             WHERE v.ticket_id = ?1 AND v.name = 'verify.done'
             AND EXISTS (SELECT 1 FROM json_each(v.payload, '$.open') WHERE value = ?2)
             AND (NOT ?3 OR (
                 json_extract(v.payload, '$.by') = ?4
                 AND EXISTS (SELECT 1 FROM review_receipts r
                             WHERE r.job_id = json_extract(v.payload, '$.job')
                             AND r.head = json_extract(v.payload, '$.commit'))
                 AND NOT EXISTS (SELECT 1 FROM events a INDEXED BY events_ticket_name
                                 WHERE a.ticket_id = ?1 AND a.name = ?5 AND a.seq > v.seq
                                 AND json_extract(a.payload, '$.commit')
                                     = json_extract(v.payload, '$.commit'))))
             ORDER BY v.seq DESC",
        )?;
        let bound = params![
            ticket.0,
            finding.0,
            self.review_trusted()?,
            REVIEW_WORKER,
            REVIEW_ASKED_AGAIN
        ];
        let rows = statement.query_map(bound, |row| Ok((row.get(0)?, JobId(row.get(1)?))))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Whether the review record `row` counts with trust on.
    fn counts(&self, row: &EventRow, asked: &HashMap<String, i64>) -> Result<bool, StoreError> {
        if record_actor(&row.payload) != Some(REVIEW_WORKER) {
            return Ok(false);
        }
        let Some(commit) = row.payload.get("commit").and_then(Value::as_str) else {
            return Ok(false);
        };
        if asked.get(commit).is_some_and(|seq| *seq > row.seq) {
            return Ok(false);
        }
        let Some(job) = row.payload.get("job").and_then(Value::as_i64) else {
            return Ok(false);
        };
        Ok(self
            .review_receipt(JobId(job))?
            .is_some_and(|receipt| receipt.head.0 == commit))
    }

    /// Record that `yardd` is posting `yard/review` on `head` of `ticket`'s
    /// repo under the counter `epoch`. Written before the call goes out, so
    /// a post is never on GitHub without its record.
    pub fn record_review_post(
        &self,
        ticket: TicketId,
        repo: &str,
        head: &CommitSha,
        epoch: i64,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO review_posts (ticket_id, repo, head, epoch, at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![ticket.0, repo, head.0, epoch, self.now().0],
        )?;
        Ok(())
    }

    /// Whether the record of `ticket` held an event on `head` before the
    /// counter last rose, and holds no review of it by the review worker
    /// since: a head that may carry a `yard/review` status posted before any
    /// post was recorded with a counter, and that has not been reviewed again.
    pub fn head_older_than_trust(
        &self,
        ticket: TicketId,
        head: &CommitSha,
    ) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            "WITH mark AS (SELECT event_seq AS seq FROM review_trust_epoch WHERE id = 1)
             SELECT EXISTS (SELECT 1 FROM events
                 WHERE ticket_id = ?1 AND json_extract(payload, '$.commit') = ?2
                   AND seq <= (SELECT seq FROM mark))
                AND NOT EXISTS (SELECT 1 FROM events
                 WHERE ticket_id = ?1 AND json_extract(payload, '$.commit') = ?2
                   AND name = 'review.done' AND json_extract(payload, '$.by') = ?3
                   AND seq > (SELECT seq FROM mark))",
            params![ticket.0, head.0, REVIEW_WORKER],
            |row| row.get(0),
        )?)
    }

    /// The counter the newest `yard/review` post on `head` of `ticket` was
    /// recorded under; `None` when none was recorded.
    pub fn review_post_epoch(
        &self,
        ticket: TicketId,
        head: &CommitSha,
    ) -> Result<Option<i64>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT epoch FROM review_posts WHERE ticket_id = ?1 AND head = ?2
                 ORDER BY seq DESC LIMIT 1",
                params![ticket.0, head.0],
                |row| row.get(0),
            )
            .optional()?)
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
        // The counter rises in the transaction that writes the switch: a
        // pass that read it before acts on nothing after (the fence).
        self.conn.execute(
            "UPDATE review_trust_epoch SET epoch = epoch + 1,
                    event_seq = (SELECT COALESCE(MAX(seq), 0) FROM events)
             WHERE id = 1",
            [],
        )?;
        // Every review so far stops counting.
        self.fill_every_counted()?;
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
    fn a_refused_started_for_a_key_naming_no_ticket_is_in_the_audit_log() {
        let (store, _clock) = store();
        store.refuse_receipt("no-such-key", 4, "no launch").unwrap();
        let rows = store.audit_rows().unwrap();
        assert!(
            rows.iter()
                .any(|(actor, action, subject)| actor == REVIEW_WORKER
                    && action == REVIEW_RECEIPT_REFUSED
                    && subject.contains("no-such-key")),
            "{rows:?}"
        );
    }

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

    use crate::values::runner::{JobKind, JobState};

    /// A ticket with trust on and one `kind` job ordered from the review
    /// worker on `head`: the store, the job, its nonce and the repo.
    fn ordered(kind: JobKind, head: &str) -> (Store, crate::store::Job, String, String) {
        let (store, _clock) = store();
        let id = ticket(&store, "t", &[]).id;
        let repo = store.ticket(id).unwrap().repo;
        store.trust_reviews("admin").unwrap();
        let run = store.start_run(id, "box").unwrap();
        let job = store.new_job(run, id, kind).unwrap();
        let nonce = store
            .order_review(&job.key, &CommitSha(head.to_string()))
            .unwrap();
        (store, job, nonce, repo)
    }

    fn answer(key: &str, nonce: &str, head: &str) -> ReviewAnswer {
        ReviewAnswer {
            key: key.to_string(),
            nonce: nonce.to_string(),
            head: head.to_string(),
        }
    }

    #[test]
    fn trust_on_raises_the_counter_in_the_same_write() {
        let (store, _clock) = store();
        assert_eq!(store.review_epoch().unwrap(), 0);
        store.trust_reviews("admin").unwrap();
        assert_eq!(store.review_epoch().unwrap(), 1);
        store.trust_reviews("admin").unwrap_err();
        assert_eq!(store.review_epoch().unwrap(), 1);
    }

    #[test]
    fn a_nonce_is_sixteen_random_bytes_and_new_for_each_order() {
        let (store, job, first, _repo) = ordered(JobKind::Review, "c1");
        assert_eq!(first.len(), 32);
        let second = store
            .order_review(&job.key, &CommitSha("c1".into()))
            .unwrap();
        assert_ne!(first, second);
    }

    #[test]
    fn a_matching_answer_writes_one_receipt_and_its_event() {
        for kind in [JobKind::Review, JobKind::Behaviour, JobKind::Verify] {
            let (store, job, nonce, repo) = ordered(kind, "c1");
            let how = ReceiptAnswer::Started;
            let receipt = store
                .record_receipt(&answer(&job.key, &nonce, "c1"), how, "conn", 1)
                .unwrap()
                .unwrap();
            assert_eq!(
                (receipt.job, receipt.repo.as_str()),
                (job.id, repo.as_str())
            );
            assert_eq!(receipt.head, CommitSha("c1".into()));
            // Another answer for it changes nothing.
            let again = store
                .record_receipt(&answer(&job.key, &nonce, "c1"), ReceiptAnswer::Find, "c", 2)
                .unwrap()
                .unwrap();
            assert_eq!(again, receipt);
            let receipts = store
                .events(receipt.ticket)
                .unwrap()
                .into_iter()
                .filter(|row| row.name == REVIEW_RECEIPT)
                .count();
            assert_eq!(receipts, 1, "{kind:?}");
        }
    }

    #[test]
    fn an_answer_for_another_order_another_head_or_an_ended_job_writes_none() {
        let (store, job, nonce, _repo) = ordered(JobKind::Review, "c2");
        let find = ReceiptAnswer::Find;
        // Left from an earlier order: its nonce is not the row's.
        let stale = store
            .record_receipt(&answer(&job.key, "00", "c2"), find, "c", 1)
            .unwrap();
        assert!(stale.unwrap_err().contains("another order"));
        // For an earlier head.
        let earlier = store
            .record_receipt(&answer(&job.key, &nonce, "c1"), find, "c", 1)
            .unwrap();
        assert!(earlier.unwrap_err().contains("head c1"));
        assert_eq!(store.review_receipt(job.id).unwrap(), None);
        // Ended: yardd recorded its end.
        store
            .finish_job(job.id, JobState::Succeeded, "", None)
            .unwrap();
        let ended = store
            .record_receipt(
                &answer(&job.key, &nonce, "c2"),
                ReceiptAnswer::Result,
                "c",
                1,
            )
            .unwrap();
        assert!(ended.unwrap_err().contains("end"));
        assert_eq!(store.review_receipt(job.id).unwrap(), None);
    }

    #[test]
    fn a_started_for_an_unknown_job_is_recorded_as_refused() {
        let (store, job, nonce, _repo) = ordered(JobKind::Review, "c1");
        let unknown = format!("{}9", job.key);
        let refused = store
            .record_receipt(
                &answer(&unknown, &nonce, "c1"),
                ReceiptAnswer::Started,
                "c",
                7,
            )
            .unwrap();
        assert!(refused.unwrap_err().contains("ordered no job"));
        let ticket = store.review_receipt_of(&unknown).unwrap();
        assert_eq!(ticket, None);
        let rows = store.events(TicketId(1)).unwrap();
        let refusal = rows
            .iter()
            .find(|row| row.name == REVIEW_RECEIPT_REFUSED)
            .expect("a refusal");
        assert_eq!(refusal.payload["key"], unknown);
        assert_eq!(refusal.payload["id"], 7);
        // A `find` that matches nothing is not recorded: it is asked often.
        store
            .record_receipt(&answer(&unknown, &nonce, "c1"), ReceiptAnswer::Find, "c", 8)
            .unwrap()
            .unwrap_err();
        let refusals = store
            .events(TicketId(1))
            .unwrap()
            .into_iter()
            .filter(|row| row.name == REVIEW_RECEIPT_REFUSED)
            .count();
        assert_eq!(refusals, 1);
    }

    #[test]
    fn a_job_not_ordered_from_the_review_worker_gets_no_receipt() {
        let (store, _clock) = store();
        let id = ticket(&store, "t", &[]).id;
        store.trust_reviews("admin").unwrap();
        let run = store.start_run(id, "box").unwrap();
        // Reserved, never sent: no nonce on its row.
        let reserved = store.new_job(run, id, JobKind::Review).unwrap();
        let refused = store
            .record_receipt(
                &answer(&reserved.key, "", "c1"),
                ReceiptAnswer::Started,
                "c",
                1,
            )
            .unwrap();
        assert!(refused.unwrap_err().contains("never ordered"));
        // A build is not the review worker's, nonce or none.
        let build = store.new_job(run, id, JobKind::Build).unwrap();
        let refused = store
            .record_receipt(
                &answer(&build.key, "", "c1"),
                ReceiptAnswer::Started,
                "c",
                1,
            )
            .unwrap();
        assert!(refused.unwrap_err().contains("not the review worker's"));
    }

    #[test]
    fn a_token_goes_only_with_a_receipt_for_its_repo_while_the_job_runs() {
        let (store, job, nonce, repo) = ordered(JobKind::Verify, "c1");
        let key = Some(job.key.as_str());
        // The nonce on the row, written at the send, grants nothing.
        assert!(store.review_grant(&repo, key).unwrap().is_err());
        store
            .record_receipt(
                &answer(&job.key, &nonce, "c1"),
                ReceiptAnswer::Started,
                "c",
                1,
            )
            .unwrap()
            .unwrap();
        store.review_grant(&repo, key).unwrap().unwrap();
        assert!(store.review_grant("example/other", key).unwrap().is_err());
        assert!(store.review_grant(&repo, None).unwrap().is_err());
        store
            .finish_job(job.id, JobState::Succeeded, "", None)
            .unwrap();
        let ended = store.review_grant(&repo, key).unwrap().unwrap_err();
        assert!(ended.contains("ended"), "{ended}");
        // The send's mark is gone: no column of the job row is set at the
        // send but the order's nonce and head, which grant nothing above.
        let columns: Vec<String> = store
            .conn
            .prepare("SELECT name FROM pragma_table_info('jobs')")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert!(
            !columns.iter().any(|name| name == "review_sent"),
            "{columns:?}"
        );
        let sent: Vec<_> = columns
            .iter()
            .filter(|name| name.starts_with("review_"))
            .collect();
        assert_eq!(sent, ["review_nonce", "review_head"]);
    }

    #[test]
    fn with_trust_on_a_record_counts_only_with_a_receipt_on_its_head() {
        let (store, job, nonce, _repo) = ordered(JobKind::Review, "c1");
        let row = |seq, name: &str, payload: Value| EventRow {
            seq,
            ticket: TicketId(1),
            name: name.to_string(),
            payload,
            at: Timestamp(0),
        };
        let job_id = job.id.0;
        let rows = vec![
            row(1, "ci.passed", json!({"commit": "c1"})),
            row(2, "review.done", json!({"job": job_id, "commit": "c1"})),
            row(
                3,
                "review.done",
                json!({"job": job_id, "commit": "c1", "by": "admin"}),
            ),
            row(
                4,
                "verify.done",
                json!({"job": job_id, "commit": "c1", "by": REVIEW_WORKER}),
            ),
            row(
                5,
                "verify.done",
                json!({"job": job_id, "commit": "c2", "by": REVIEW_WORKER}),
            ),
        ];
        // No receipt yet: no review record counts.
        let names = |rows: Vec<EventRow>| rows.into_iter().map(|r| r.seq).collect::<Vec<_>>();
        assert_eq!(names(store.counting(rows.clone()).unwrap()), [1]);
        store
            .record_receipt(
                &answer(&job.key, &nonce, "c1"),
                ReceiptAnswer::Result,
                "c",
                1,
            )
            .unwrap()
            .unwrap();
        // The record on another head does not count with the receipt.
        assert_eq!(names(store.counting(rows.clone()).unwrap()), [1, 4]);
        // Asked again on the head: the records before it no longer count.
        let mut again = rows.clone();
        again.push(row(
            6,
            REVIEW_ASKED_AGAIN,
            json!({"commit": "c1", "epoch": 1}),
        ));
        assert_eq!(names(store.counting(again).unwrap()), [1, 6]);
    }

    #[test]
    fn with_trust_off_every_record_counts() {
        let (store, _clock) = store();
        let rows = vec![EventRow {
            seq: 1,
            ticket: TicketId(1),
            name: "review.done".to_string(),
            payload: json!({"job": 1, "commit": "c1"}),
            at: Timestamp(0),
        }];
        assert_eq!(store.counting(rows.clone()).unwrap(), rows);
    }

    #[test]
    fn a_post_is_kept_with_its_counter() {
        let (store, _clock) = store();
        let id = ticket(&store, "t", &[]).id;
        let head = CommitSha("c1".into());
        assert_eq!(store.review_post_epoch(id, &head).unwrap(), None);
        store.record_review_post(id, "o/r", &head, 0).unwrap();
        store.record_review_post(id, "o/r", &head, 1).unwrap();
        assert_eq!(store.review_post_epoch(id, &head).unwrap(), Some(1));
    }
}
