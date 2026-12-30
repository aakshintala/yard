//! The session log as stored (`docs/design/harness.md`, section 3): one
//! `session_runs` row per run of a session and its `session_events`, with a
//! full-text index over their text.
//!
//! A batch of events is stored only when it starts at the number the run
//! expects next, so a sender that restarted, or a `yardd` that did, is told
//! where to send from and nothing is lost or stored twice.

use rusqlite::{OptionalExtension, params};
use serde::Serialize;
use serde_json::Value;

use super::{Store, StoreError, TicketState, text};
use crate::values::ids::{TicketId, Timestamp};
use crate::values::runner::JobKind;

const DAY_MS: i64 = 24 * 60 * 60 * 1000;

/// A `session_runs` row.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct SessionRun {
    pub(crate) id: i64,
    /// The job's key.
    pub(crate) job: String,
    pub(crate) session_id: Option<String>,
    pub(crate) ticket: Option<TicketId>,
    /// The role, for an activation.
    pub(crate) role: Option<String>,
    pub(crate) kind: String,
    /// `author` or `review`, for a ticket's job.
    pub(crate) side: Option<String>,
    pub(crate) outside: bool,
    pub(crate) harness: Option<String>,
    pub(crate) model: Option<String>,
    pub(crate) started_at: Timestamp,
    pub(crate) ended_at: Option<Timestamp>,
    /// How many secrets were removed from its events.
    pub(crate) removed: i64,
    /// How many events were stored: the number the next one gets.
    pub(crate) events: i64,
    /// When its events were deleted by age; the row stays.
    pub(crate) pruned_at: Option<Timestamp>,
    /// The immutable host its job ran on; none when no route was recorded.
    pub(crate) host: Option<String>,
    /// What its job cost, estimated or not; none until the job gave one, and
    /// for an activation.
    pub(crate) cost_usd: Option<f64>,
    /// How its job ended: `done`, `failed` or `stopped`; none while the job
    /// runs, and for an activation.
    pub(crate) outcome: Option<String>,
}

/// A `session_events` row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct SessionEvent {
    pub(crate) run: i64,
    pub(crate) n: i64,
    pub(crate) at: Timestamp,
    pub(crate) kind: String,
    pub(crate) text: String,
    pub(crate) meta: Value,
}

pub(super) const RUN_COLUMNS: &str = "id, job, session_id, ticket, role, kind, side, outside, harness, model, \
     started_at, ended_at, removed, events, pruned_at, \
     COALESCE((SELECT COALESCE(jobs.slot_host, jobs.host, runs.host, \
       (SELECT role_routes.host FROM role_routes WHERE role_routes.activation = jobs.parent)) FROM jobs \
      LEFT JOIN runs ON runs.id = jobs.run_id WHERE jobs.key = session_runs.job), \
      (SELECT role_routes.host FROM role_routes JOIN activations ON activations.id = role_routes.activation \
       WHERE role_routes.key = session_runs.job AND activations.started_at IS NOT NULL)), \
     (SELECT jobs.cost_usd FROM jobs WHERE jobs.key = session_runs.job), \
     (SELECT jobs.state FROM jobs WHERE jobs.key = session_runs.job), \
     (SELECT jobs.reason FROM jobs WHERE jobs.key = session_runs.job)";

/// How a job with this `state` and `reason` ended, as a run shows it. A job
/// that asked a question or gave findings ends `failed` in its row
/// (`docs/design/pipeline.md`, "Why a job failed"), and did its work.
fn outcome(state: Option<&str>, reason: Option<&str>) -> Option<String> {
    let outcome = match (state?, reason) {
        ("succeeded", _) | (_, Some("question" | "findings")) => "done",
        (_, Some("stopped" | "discarded")) => "stopped",
        _ => "failed",
    };
    Some(outcome.to_string())
}

pub(super) fn row_run(row: &rusqlite::Row<'_>) -> rusqlite::Result<SessionRun> {
    Ok(SessionRun {
        id: row.get(0)?,
        job: row.get(1)?,
        session_id: row.get(2)?,
        ticket: row.get::<_, Option<i64>>(3)?.map(TicketId),
        role: row.get(4)?,
        kind: row.get(5)?,
        side: row.get(6)?,
        outside: row.get(7)?,
        harness: row.get(8)?,
        model: row.get(9)?,
        started_at: Timestamp(row.get(10)?),
        ended_at: row.get::<_, Option<i64>>(11)?.map(Timestamp),
        removed: row.get(12)?,
        events: row.get(13)?,
        pruned_at: row.get::<_, Option<i64>>(14)?.map(Timestamp),
        host: row.get(15)?,
        cost_usd: row.get(16)?,
        outcome: outcome(
            row.get::<_, Option<String>>(17)?.as_deref(),
            row.get::<_, Option<String>>(18)?.as_deref(),
        ),
    })
}

/// Which side of a ticket a job's kind is on.
pub(super) fn side(kind: Option<JobKind>) -> Option<&'static str> {
    match kind? {
        JobKind::Build | JobKind::Fix | JobKind::Diagnose | JobKind::Questions | JobKind::Plan => {
            Some("author")
        }
        JobKind::Review | JobKind::Behaviour | JobKind::Verify | JobKind::PlanVerify => {
            Some("review")
        }
        JobKind::Check | JobKind::Activation | JobKind::Helper => None,
    }
}

impl Store {
    /// Store `events`, numbered from `from`, for the job keyed `job`, when
    /// `from` is the number its run expects next. Returns the number the
    /// next batch must start at: past this batch when it was stored, else
    /// the one expected, which the sender sends again from. The run's row
    /// is made with the first batch.
    pub fn log_append(&self, job: &str, from: u64, events: &[Value]) -> Result<u64, StoreError> {
        let tx = self.transaction()?;
        let first_at = match events
            .first()
            .and_then(|e| e.get("at"))
            .and_then(Value::as_i64)
        {
            Some(at) => at,
            None => self.conn.query_row(
                "SELECT COALESCE(
                    (SELECT started_at FROM jobs WHERE key = ?1),
                    (SELECT started_at FROM activations WHERE key = ?1), ?2)",
                params![job, self.now().0],
                |row| row.get(0),
            )?,
        };
        let run = match self.session_run(job)? {
            Some(run) => run,
            None => self.new_session_run(job, Timestamp(first_at))?,
        };
        let expected = u64::try_from(run.events).unwrap_or(0);
        if from != expected {
            return Ok(expected);
        }
        if events.is_empty() {
            // Empty ended sessions are still runs a caller must be able to
            // list. Persist the row made above even without an event.
            tx.commit()?;
            return Ok(expected);
        }
        let mut removed = 0;
        let mut ended = None;
        for (i, event) in events.iter().enumerate() {
            let n = from + i as u64;
            let at = event
                .get("at")
                .and_then(Value::as_i64)
                .unwrap_or(self.now().0);
            let kind = event
                .get("kind")
                .and_then(Value::as_str)
                .unwrap_or("unknown");
            let body = event
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let mut meta = event.clone();
            if let Some(map) = meta.as_object_mut() {
                for key in ["kind", "at", "text"] {
                    map.remove(key);
                }
            } else {
                meta = Value::Object(Default::default());
            }
            removed += meta.get("removed").and_then(Value::as_i64).unwrap_or(0);
            if kind == "end" {
                ended = Some(at);
            }
            if kind == "call1_usage" {
                // A retry can emit another first-response marker. Only the first
                // marker of this activation's job is authoritative, even if null.
                self.conn.execute(
                    "UPDATE activations SET call1_input = ?2, call1_cache_read = ?3,
                         call1_cache_write = ?4
                     WHERE key = ?1 AND resumed = 0 AND NOT EXISTS
                         (SELECT 1 FROM session_events WHERE run = ?5 AND kind = 'call1_usage')",
                    params![
                        job,
                        event.get("input").and_then(Value::as_i64),
                        event.get("cache_read").and_then(Value::as_i64),
                        event.get("cache_write").and_then(Value::as_i64),
                        run.id
                    ],
                )?;
            }
            let result = meta
                .get("result")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            self.conn.execute(
                "INSERT INTO session_events (run, n, at, kind, text, meta)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![run.id, n as i64, at, kind, body, meta.to_string()],
            )?;
            let id = self.conn.last_insert_rowid();
            self.conn.execute(
                "INSERT INTO session_events_fts (rowid, text, result) VALUES (?1, ?2, ?3)",
                params![id, body, result],
            )?;
        }
        let next = from + events.len() as u64;
        self.conn.execute(
            "UPDATE session_runs SET events = ?2, removed = removed + ?3,
                 ended_at = COALESCE(?4, ended_at),
                 session_id = COALESCE(session_id,
                     (SELECT session_id FROM jobs WHERE key = session_runs.job)),
                 harness = COALESCE(harness,
                     (SELECT harness FROM jobs WHERE key = session_runs.job))
             WHERE id = ?1",
            params![run.id, next as i64, removed, ended],
        )?;
        tx.commit()?;
        Ok(next)
    }

    /// The run row for `job`, from what the store knows of the job: its
    /// `jobs` row and ticket, or its activation.
    fn new_session_run(&self, job: &str, started_at: Timestamp) -> Result<SessionRun, StoreError> {
        let kind = crate::values::job_key::key_kind(job);
        let ticket = crate::values::job_key::key_ticket(job)
            .and_then(|t| t.trim_start_matches("t-").parse::<i64>().ok())
            .filter(|t| *t > 0);
        type JobRow = (
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
        );
        let row: Option<JobRow> = self
            .conn
            .query_row(
                "SELECT model, harness, session_id, caller FROM jobs WHERE key = ?1",
                [job],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()?;
        let activation: Option<(String, Option<String>, Option<i64>)> = self
            .conn
            .query_row(
                // A helper job is read as its parent activation is.
                "SELECT role, model, ticket FROM activations
                 WHERE key = ?1 OR id = (SELECT parent FROM jobs WHERE key = ?1)",
                [job],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let (model, harness, session_id, caller) = row.unwrap_or_default();
        // A job the chief or the owner ran outside any activation is listed
        // under its caller (t-1211).
        let role = activation.as_ref().map(|a| a.0.clone()).or(caller);
        let model = model.or_else(|| activation.as_ref().and_then(|a| a.1.clone()));
        let ticket = ticket.or_else(|| activation.as_ref().and_then(|a| a.2));
        let outside: bool = match ticket {
            Some(ticket) => self
                .conn
                .query_row(
                    "SELECT outside FROM tickets WHERE id = ?1",
                    [ticket],
                    |row| row.get(0),
                )
                .optional()?
                .unwrap_or(false),
            None => false,
        };
        let kind_name = kind.map_or_else(|| "unknown".to_string(), |k| k.to_string());
        self.conn.execute(
            "INSERT INTO session_runs (job, session_id, ticket, role, kind, side, outside,
                 harness, model, started_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                job,
                session_id,
                ticket,
                role,
                kind_name,
                side(kind),
                outside,
                harness,
                model,
                started_at.0
            ],
        )?;
        self.session_run(job)?
            .ok_or(StoreError::Sqlite(rusqlite::Error::QueryReturnedNoRows))
    }

    /// Whether a session run (a row of `session_runs`) has this id, whether or
    /// not the reader may see it. `yard session show` falls back to a job's
    /// log only when no session run has the number.
    pub(crate) fn session_run_exists(&self, id: i64) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM session_runs WHERE id = ?1)",
            [id],
            |row| row.get(0),
        )?)
    }

    /// The key and kind (`build`, `check`, ...) of the job numbered `id`, if
    /// a job has that number. `yard session show` and `yard job log` name a
    /// job by its number.
    pub(crate) fn job_key_kind(&self, id: i64) -> Result<Option<(String, String)>, StoreError> {
        Ok(self
            .conn
            .query_row("SELECT key, kind FROM jobs WHERE id = ?1", [id], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .optional()?)
    }

    /// The run of the job keyed `job`, if any of its events was stored.
    pub(crate) fn session_run(&self, job: &str) -> Result<Option<SessionRun>, StoreError> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {RUN_COLUMNS} FROM session_runs WHERE job = ?1"),
                [job],
                row_run,
            )
            .optional()?)
    }

    /// When the last stored event of the job keyed `job`'s session log was
    /// written, by the event's own time; none while none is stored. The
    /// watch reads it as a remote job's activity (pipeline.md, "The watch").
    pub(crate) fn session_last_at(&self, job: &str) -> Result<Option<Timestamp>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT session_events.at FROM session_events
                 JOIN session_runs ON session_runs.id = session_events.run
                 WHERE session_runs.job = ?1
                 ORDER BY session_events.n DESC LIMIT 1",
                [job],
                |row| row.get::<_, i64>(0),
            )
            .optional()?
            .map(Timestamp))
    }

    /// The host a job ran on, including a slot helper's placed host; none
    /// for an unplaced helper, activation, or unknown key.
    pub(crate) fn job_host(&self, job: &str) -> Result<Option<String>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT COALESCE(jobs.slot_host, jobs.host, runs.host) FROM jobs
                 LEFT JOIN runs ON runs.id = jobs.run_id WHERE jobs.key = ?1",
                [job],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten())
    }

    /// Whether `job` is the key of a helper job's row.
    pub(crate) fn job_is_helper(&self, job: &str) -> Result<bool, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT 1 FROM jobs WHERE key = ?1 AND kind = ?2",
                params![job, text(&JobKind::Helper)?],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }

    /// Whether the job keyed `job` is of a closed ticket, merged or not. A
    /// parked ticket is open, and a key that names no ticket is not closed.
    pub(crate) fn job_ticket_closed(&self, job: &str) -> Result<bool, StoreError> {
        let id = crate::values::job_key::key_ticket(job)
            .and_then(|t| t.strip_prefix("t-")?.parse::<i64>().ok());
        let Some(id) = id else {
            return Ok(false);
        };
        let state: Option<String> = self
            .conn
            .query_row("SELECT state FROM tickets WHERE id = ?1", [id], |row| {
                row.get(0)
            })
            .optional()?;
        Ok(state == Some(text(&TicketState::Closed)?))
    }

    /// The number the next event of the job keyed `job` gets: 0 before any.
    pub(crate) fn log_next(&self, job: &str) -> Result<u64, StoreError> {
        Ok(self
            .session_run(job)?
            .map_or(0, |run| u64::try_from(run.events).unwrap_or(0)))
    }

    /// The events of run `run`, in order.
    #[cfg(test)]
    pub(crate) fn session_events(&self, run: i64) -> Result<Vec<SessionEvent>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT run, n, at, kind, text, meta FROM session_events WHERE run = ?1 ORDER BY n",
        )?;
        let events = statement
            .query_map([run], |row| {
                let meta: String = row.get(5)?;
                Ok(SessionEvent {
                    run: row.get(0)?,
                    n: row.get(1)?,
                    at: Timestamp(row.get(2)?),
                    kind: row.get(3)?,
                    text: row.get(4)?,
                    meta: serde_json::from_str(&meta).unwrap_or(Value::Null),
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(events)
    }

    /// The run and number of each event whose text matches the full-text
    /// query `words`, newest first; with `results`, a tool's result is
    /// searched too.
    #[cfg(test)]
    pub(crate) fn search_session_events(
        &self,
        words: &str,
        results: bool,
    ) -> Result<Vec<(i64, i64)>, StoreError> {
        let query = match results {
            true => words.to_string(),
            false => format!("text : ({words})"),
        };
        let mut statement = self.conn.prepare(
            "SELECT e.run, e.n FROM session_events_fts f
             JOIN session_events e ON e.id = f.rowid
             WHERE session_events_fts MATCH ?1
             ORDER BY e.at DESC, e.id DESC",
        )?;
        let found = statement
            .query_map([query], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?;
        Ok(found)
    }

    /// Delete the events of each run past `keep_days`, keeping its row and
    /// counts. A run of a ticket that is open is kept whatever its age, and
    /// one of a closed ticket until [`KEEP_AFTER_CLOSE_DAYS`] after the
    /// ticket closed: its last event, since a close records one and nothing
    /// follows it. Returns how many runs lost their events.
    ///
    /// [`KEEP_AFTER_CLOSE_DAYS`]: crate::values::constants::KEEP_AFTER_CLOSE_DAYS
    pub(crate) fn prune_session_log(&self, keep_days: u64) -> Result<usize, StoreError> {
        let now = self.now().0;
        let days = |n: u64| i64::try_from(n).unwrap_or(i64::MAX / DAY_MS) * DAY_MS;
        let before = now.saturating_sub(days(keep_days));
        let closed_before =
            now.saturating_sub(days(crate::values::constants::KEEP_AFTER_CLOSE_DAYS));
        // Read first with no write lock: most passes find nothing to delete.
        if self.prunable_runs(before, closed_before)?.is_empty() {
            return Ok(0);
        }
        let tx = self.transaction()?;
        let runs = self.prunable_runs(before, closed_before)?;
        for run in &runs {
            self.conn.execute(
                "DELETE FROM session_events_fts
                 WHERE rowid IN (SELECT id FROM session_events WHERE run = ?1)",
                [run],
            )?;
            self.conn
                .execute("DELETE FROM session_events WHERE run = ?1", [run])?;
            self.conn.execute(
                "UPDATE session_runs SET pruned_at = ?2 WHERE id = ?1",
                params![run, now],
            )?;
        }
        tx.commit()?;
        Ok(runs.len())
    }

    /// The runs [`Store::prune_session_log`] is to empty.
    fn prunable_runs(&self, before: i64, closed_before: i64) -> Result<Vec<i64>, StoreError> {
        let mut statement = self.conn.prepare(PRUNABLE_RUNS)?;
        let runs = statement
            .query_map(
                params![before, text(&TicketState::Closed)?, closed_before],
                |row| row.get(0),
            )?
            .collect::<Result<_, _>>()?;
        Ok(runs)
    }
}

/// `seq > 0` lets the ticket's last time come from `events_ticket_at` alone,
/// with no event row read.
const PRUNABLE_RUNS: &str = "SELECT r.id FROM session_runs r
     LEFT JOIN tickets t ON t.id = r.ticket
     WHERE r.pruned_at IS NULL
       AND COALESCE(r.ended_at, r.started_at) < ?1
       AND (t.id IS NULL
            OR (t.state = ?2
                AND COALESCE((SELECT MAX(at) FROM events e
                              WHERE e.ticket_id = t.id AND e.seq > 0), 0) < ?3))";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testing::{store, ticket};
    use serde_json::json;

    fn events(from: u64, count: u64) -> Vec<Value> {
        (from..from + count)
            .map(|i| json!({"kind": "said", "at": 1_000 + i as i64, "text": format!("event {i}")}))
            .collect()
    }

    #[test]
    fn call1_usage_is_stored_once_for_fresh_activations_and_averaged_without_nulls() {
        let (store, _) = store();
        let now = store.now().0;
        for (id, resumes, resumed) in [
            (1, None, 0),
            (2, None, 0),
            (3, Some(1), 0),
            (4, None, 0),
            (5, Some(1), 1),
        ] {
            let key = format!("t-0-activation-5-{id}");
            store.conn.execute(
                "INSERT INTO activations (id, role, subject_kind, state, key, queued_at, started_at, resumes, resumed) VALUES (?1, 'coordinator', 'due', 'running', ?2, ?3, ?3, ?4, ?5)",
                params![id, key, now, resumes, resumed],
            ).unwrap();
        }
        let event = json!({"kind":"call1_usage", "input":7, "cache_read":8, "cache_write":9});
        let later = json!({"kind":"call1_usage", "input":70, "cache_read":80, "cache_write":90});
        store
            .log_append("t-0-activation-5-1", 0, &[event.clone(), later.clone()])
            .unwrap();
        store
            .log_append("t-0-activation-5-3", 0, std::slice::from_ref(&event))
            .unwrap();
        store.log_append("t-0-activation-5-5", 0, &[event]).unwrap();
        store
            .log_append(
                "t-0-activation-5-4",
                0,
                &[json!({"kind":"call1_usage"}), later],
            )
            .unwrap();
        let first = store.activation(1).unwrap();
        assert_eq!(
            (
                first.call1_input,
                first.call1_cache_read,
                first.call1_cache_write
            ),
            (Some(7), Some(8), Some(9))
        );
        let fresh_followup = store.activation(3).unwrap();
        assert_eq!(fresh_followup.call1_cache_write, Some(9));
        for id in [2, 4, 5] {
            let a = store.activation(id).unwrap();
            assert_eq!(
                (a.call1_input, a.call1_cache_read, a.call1_cache_write),
                (None, None, None)
            );
        }
        assert_eq!(
            store.call1_cache_write_stats(24).unwrap(),
            vec![("coordinator".into(), Some(9.0), 2)]
        );
    }

    /// A batch is stored only from the number expected; a sender told
    /// another number sends from it, and nothing is stored twice.
    #[test]
    fn a_batch_is_stored_only_from_the_number_expected() {
        let (store, _) = store();
        let job = "t-0-activation-5-9";
        assert_eq!(store.log_next(job).unwrap(), 0);
        assert_eq!(store.log_append(job, 0, &events(0, 3)).unwrap(), 3);
        // A repeat of the first batch, as from a restarted sender.
        assert_eq!(store.log_append(job, 0, &events(0, 3)).unwrap(), 3);
        // A gap, as after a batch lost on the way.
        assert_eq!(store.log_append(job, 5, &events(5, 1)).unwrap(), 3);
        assert_eq!(store.log_append(job, 3, &events(3, 3)).unwrap(), 6);
        let run = store.session_run(job).unwrap().unwrap();
        let stored = store.session_events(run.id).unwrap();
        let texts: Vec<&str> = stored.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(
            texts,
            [
                "event 0", "event 1", "event 2", "event 3", "event 4", "event 5"
            ]
        );
        assert_eq!(run.kind, "activation");
        assert_eq!(run.ticket, None);
    }

    /// The removals are summed onto the run, the end ends it, and a tool's
    /// result is searched only when asked for.
    #[test]
    fn removals_are_counted_and_results_searched_apart() {
        let (store, _) = store();
        let t = ticket(&store, "a", &[]);
        let job = format!("t-{}-build-100-1", t.id.0);
        let batch = [
            json!({"kind": "told", "at": 1, "text": "build the widget", "removed": 1}),
            json!({"kind": "tool", "at": 2, "name": "Bash", "text": "{\"command\":\"ls\"}",
                "result": "zebrafile", "failed": false, "left_out": 0, "removed": 2}),
            json!({"kind": "end", "at": 3, "status": "DONE", "text": ""}),
        ];
        assert_eq!(store.log_append(&job, 0, &batch).unwrap(), 3);
        let run = store.session_run(&job).unwrap().unwrap();
        assert_eq!(run.removed, 3);
        assert_eq!(run.ended_at, Some(Timestamp(3)));
        assert_eq!(run.ticket, Some(t.id));
        assert_eq!(run.side.as_deref(), Some("author"));
        assert_eq!(
            store.search_session_events("widget", false).unwrap(),
            [(run.id, 0)]
        );
        assert!(
            store
                .search_session_events("zebrafile", false)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            store.search_session_events("zebrafile", true).unwrap(),
            [(run.id, 1)]
        );
        let tool = &store.session_events(run.id).unwrap()[1];
        assert_eq!(tool.meta["result"], "zebrafile");
        assert_eq!(tool.meta["name"], "Bash");
    }

    /// Past `keep_days` a run of a closed ticket loses its events and
    /// keeps its row; one of an open ticket keeps both.
    #[test]
    fn old_runs_of_closed_tickets_lose_their_events_and_keep_their_rows() {
        let (store, clock) = store();
        let open = ticket(&store, "open", &[]);
        let closed = ticket(&store, "closed", &[]);
        store.close_ticket(closed.id).unwrap();
        let of_open = format!("t-{}-build-1-1", open.id.0);
        let of_closed = format!("t-{}-build-1-2", closed.id.0);
        let batch = [
            json!({"kind": "said", "at": 1_000, "text": "kept words"}),
            json!({"kind": "end", "at": 1_001, "status": "DONE", "text": "", "removed": 1}),
        ];
        store.log_append(&of_open, 0, &batch).unwrap();
        store.log_append(&of_closed, 0, &batch).unwrap();

        // Within `keep_days`: nothing goes.
        clock.advance(std::time::Duration::from_secs(89 * 86_400));
        assert_eq!(store.prune_session_log(90).unwrap(), 0);

        clock.advance(std::time::Duration::from_secs(2 * 86_400));
        assert_eq!(store.prune_session_log(90).unwrap(), 1);
        let gone = store.session_run(&of_closed).unwrap().unwrap();
        assert!(store.session_events(gone.id).unwrap().is_empty());
        assert_eq!((gone.events, gone.removed), (2, 1));
        assert!(gone.pruned_at.is_some());
        // The index lost them too.
        let kept = store.session_run(&of_open).unwrap().unwrap();
        assert_eq!(
            store.search_session_events("kept", false).unwrap(),
            [(kept.id, 0)]
        );
        assert_eq!(store.session_events(kept.id).unwrap().len(), 2);
        assert_eq!(kept.pruned_at, None);
        // A late repeat of a pruned run's batch stores nothing.
        assert_eq!(store.log_append(&of_closed, 0, &batch).unwrap(), 2);
        assert!(store.session_events(gone.id).unwrap().is_empty());
    }

    /// A job's session and harness are recorded with its result, which can
    /// come after the last batch: the run's row takes them then, and a
    /// batch sent after takes them too.
    #[test]
    fn a_run_stored_before_its_job_result_takes_the_session_and_harness() {
        use crate::values::runner::{JobKind, JobState, Usage};
        let (store, _) = store();
        let t = ticket(&store, "t", &[]);
        let run = store.start_run(t.id, "host").unwrap();
        let job = store.new_job(run, t.id, JobKind::Build).unwrap();
        let end = [
            json!({"kind": "said", "at": 1, "text": "x"}),
            json!({"kind": "end", "at": 2, "status": "DONE", "text": ""}),
        ];
        // The whole run is stored while the job's row knows nothing.
        assert_eq!(store.log_append(&job.key, 0, &end).unwrap(), 2);
        let stored = store.session_run(&job.key).unwrap().unwrap();
        assert_eq!((stored.session_id, stored.harness), (None, None));
        let usage = Usage {
            session_id: Some("sess-1".into()),
            harness: Some("claude".into()),
            ..Usage::default()
        };
        store
            .finish_job_using(job.id, JobState::Succeeded, "log", None, &usage)
            .unwrap();
        let stored = store.session_run(&job.key).unwrap().unwrap();
        assert_eq!(stored.session_id.as_deref(), Some("sess-1"));
        assert_eq!(stored.harness.as_deref(), Some("claude"));
    }

    /// A ticket closed recently keeps its runs for 30 days after the close,
    /// however old they are.
    #[test]
    fn a_run_of_a_ticket_closed_lately_is_kept_30_days() {
        let (store, clock) = store();
        let t = ticket(&store, "t", &[]);
        let job = format!("t-{}-fix-1-1", t.id.0);
        store
            .log_append(
                &job,
                0,
                &[json!({"kind": "said", "at": 1_000, "text": "x"})],
            )
            .unwrap();
        clock.advance(std::time::Duration::from_secs(100 * 86_400));
        store.close_ticket(t.id).unwrap();
        // A close records its event, whose time is the close's.
        store.append_event(t.id, "closed", &json!({})).unwrap();
        assert_eq!(store.prune_session_log(90).unwrap(), 0);
        clock.advance(std::time::Duration::from_secs(31 * 86_400));
        assert_eq!(store.prune_session_log(90).unwrap(), 1);
    }

    #[test]
    fn finding_runs_to_prune_reads_no_event_row() {
        let (store, _) = store();
        let mut statement = store
            .conn
            .prepare(&format!("EXPLAIN QUERY PLAN {PRUNABLE_RUNS}"))
            .unwrap();
        let plan: Vec<String> = statement
            .query_map(params![0, "closed", 0], |row| row.get(3))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert!(
            plan.iter()
                .any(|step| step.contains("COVERING INDEX events_ticket_at")),
            "{plan:?}"
        );
    }
}
