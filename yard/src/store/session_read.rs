//! Reading the session log (`docs/design/harness.md`, section 3, "Who
//! reads it"; ticket H8): `yard session list`, `show` and `search`, and the
//! console's routes over them, each held to the reader the caller's token
//! makes.
//!
//! | Reader | Reads |
//! |---|---|
//! | The owner, admin | Every run |
//! | A role | Every run but one in the owner's standing topic with another role |
//! | An author-side job (build, fix, diagnose, questions) | Its own ticket's author-side runs, unless the ticket is `outside`: their `told` and `said` events, and each `tool` event's name and input. Never a tool's result |
//! | Any other job, a worker, a caller with no token | Nothing |
//!
//! A refusal is [`StoreError::SessionRefused`]. `show` of a run the reader
//! may not read is refused, and so is a `--ticket` filter naming a ticket
//! a job may not read; a list or search without one leaves unreadable runs
//! out (D-222-1).
//!
//! Edit it for: What the session log shows and to whom
//! (`docs/design/harness.md`, section 3).

use rusqlite::{OptionalExtension, named_params};
use serde::Serialize;
use serde_json::Value;

use super::search::fts_query;
use super::session_log::side;
use super::{SessionEvent, SessionRun, Store, StoreError};
use crate::values::ids::{TicketId, Timestamp};

/// The rows a session search returns unless told otherwise.
pub(crate) const SESSION_SEARCH_LIMIT: usize = 50;

/// Who is reading the session log, from the caller's token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SessionReader {
    /// The owner or admin: everything.
    All,
    /// A role: everything but another role's standing topic with the owner.
    Role(String),
    /// An author-side job of `ticket`.
    Job { ticket: TicketId },
}

/// What `list` and `search` are held to.
#[derive(Debug, Clone, Default)]
pub(crate) struct RunFilter {
    pub(crate) ticket: Option<TicketId>,
    /// The run's role.
    pub(crate) role: Option<String>,
    /// Runs started (for a search, events written) at or after this time.
    pub(crate) since: Option<Timestamp>,
    /// At most this many hits; [`SESSION_SEARCH_LIMIT`] when None.
    pub(crate) limit: Option<usize>,
}

/// One event a session search found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct SessionHit {
    pub(crate) run: i64,
    pub(crate) n: i64,
    pub(crate) kind: String,
    pub(crate) ticket: Option<TicketId>,
    pub(crate) role: Option<String>,
    pub(crate) at: Timestamp,
    /// The matched text, each word found in `[` `]`.
    pub(crate) snippet: String,
}

/// The runs a reader may read, as SQL over `session_runs r`, with the named
/// parameters of [`Readable::params`].
const READABLE: &str = "(:all = 1
    OR (:role IS NOT NULL AND NOT EXISTS (
            SELECT 1 FROM activations a JOIN sessions s ON s.id = a.session_id
            WHERE (a.key = r.job
                   OR a.id = (SELECT j.parent FROM jobs j WHERE j.key = r.job))
              AND s.kind = 'dm' AND s.role != :role))
    OR (:own IS NOT NULL AND r.ticket = :own AND r.side = 'author' AND r.outside = 0
        AND NOT EXISTS (SELECT 1 FROM tickets t WHERE t.id = r.ticket AND t.outside != 0)))";

/// The run columns, as `r.` reads them.
const COLUMNS: &str = "r.id, r.job, r.session_id, r.ticket, r.role, r.kind, r.side, r.outside, \
     r.harness, r.model, r.started_at, r.ended_at, r.removed, r.events, r.pruned_at, \
     (SELECT COALESCE(jobs.slot_host, jobs.host, runs.host) FROM jobs \
      LEFT JOIN runs ON runs.id = jobs.run_id WHERE jobs.key = r.job), \
     (SELECT jobs.cost_usd FROM jobs WHERE jobs.key = r.job), \
     (SELECT jobs.state FROM jobs WHERE jobs.key = r.job), \
     (SELECT jobs.reason FROM jobs WHERE jobs.key = r.job)";

/// [`READABLE`]'s parameters for a reader.
struct Readable {
    all: i64,
    role: Option<String>,
    own: Option<i64>,
}

impl Readable {
    fn of(reader: &SessionReader) -> Readable {
        match reader {
            SessionReader::All => Readable {
                all: 1,
                role: None,
                own: None,
            },
            SessionReader::Role(role) => Readable {
                all: 0,
                role: Some(role.clone()),
                own: None,
            },
            SessionReader::Job { ticket } => Readable {
                all: 0,
                role: None,
                own: Some(ticket.0),
            },
        }
    }
}

fn refused(why: String) -> StoreError {
    StoreError::SessionRefused(why)
}

/// `event` as a job reads it: a `tool` event keeps its name and input and
/// loses every field of its result (D-222-1, 2), and the count of secrets
/// removed, which does not separate input from result.
fn for_a_job(mut event: SessionEvent) -> SessionEvent {
    if event.kind == "tool" {
        let mut meta = serde_json::Map::new();
        if let Some(name) = event.meta.get("name") {
            meta.insert("name".to_string(), name.clone());
        }
        event.meta = Value::Object(meta);
    }
    event
}

/// `run` as a job reads it: the run's count of removed secrets also counts
/// those in tool results, so it is not shown. Nor are its host and cost: a
/// job reads what a run said and did, never its `usage`.
fn as_a_job_reads(mut run: SessionRun) -> SessionRun {
    run.removed = 0;
    run.host = None;
    run.cost_usd = None;
    run
}

impl Store {
    /// The store with the job the caller's token was minted for: a lane's
    /// session log reads are held to it.
    pub(crate) fn with_caller_job(mut self, job: &str) -> Store {
        self.caller_job = Some(job.to_string());
        self
    }

    /// Who the caller is as a reader of the session log. A store with no
    /// caller is the CLI's own, opened by admin. A lane reads as the job
    /// its token names when that job is on its ticket's author side; any
    /// other job, a worker or a stranger is refused.
    pub(crate) fn session_reader(&self) -> Result<SessionReader, StoreError> {
        let name = match self.caller.as_deref() {
            None | Some(super::OWNER | "admin") => return Ok(SessionReader::All),
            Some(name) => name,
        };
        let Some(lane) = name.strip_prefix("lane:") else {
            return match name.contains(':') {
                true => Err(refused(format!(
                    "{name} may not read the session log: only the owner, a role or a job on \
                     a ticket's author side may"
                ))),
                false => Ok(SessionReader::Role(name.to_string())),
            };
        };
        let Some(job) = self.caller_job.as_deref() else {
            return Err(refused(format!(
                "{name} may not read the session log: its token names no job"
            )));
        };
        let kind = crate::values::job_key::key_kind(job);
        let ticket =
            crate::values::job_key::key_ticket(job).and_then(|t| t.parse::<TicketId>().ok());
        match (side(kind), ticket) {
            (Some("author"), Some(ticket)) if lane.parse::<TicketId>().ok() == Some(ticket) => {
                Ok(SessionReader::Job { ticket })
            }
            _ => Err(refused(format!(
                "{name} may not read the session log: a {} job reads none",
                kind.map_or_else(|| "such".to_string(), |kind| kind.to_string())
            ))),
        }
    }

    /// A job's `--ticket` filter naming a ticket it may not read is
    /// refused: it asks for what it may not read.
    fn ticket_filter_allowed(
        &self,
        reader: &SessionReader,
        filter: &RunFilter,
    ) -> Result<(), StoreError> {
        match (reader, filter.ticket) {
            (SessionReader::Job { ticket }, Some(asked)) if asked != *ticket => Err(refused(
                format!("a job of {ticket} reads only its own ticket's runs, not {asked}'s"),
            )),
            (SessionReader::Job { ticket }, Some(_)) if self.ticket_outside(*ticket)? => {
                Err(refused(format!(
                    "{ticket} is an outside ticket: no job reads its runs"
                )))
            }
            _ => Ok(()),
        }
    }

    fn ticket_outside(&self, ticket: TicketId) -> Result<bool, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT outside FROM tickets WHERE id = ?1",
                [ticket.0],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(false))
    }

    /// The runs the caller may read, newest first, held to `filter`.
    pub(crate) fn list_session_runs(
        &self,
        filter: &RunFilter,
    ) -> Result<Vec<SessionRun>, StoreError> {
        let reader = self.session_reader()?;
        self.ticket_filter_allowed(&reader, filter)?;
        let readable = Readable::of(&reader);
        let ticket_clause = if filter.ticket.is_some() {
            "r.ticket = :ticket"
        } else {
            ":ticket IS NULL"
        };
        let mut statement = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM session_runs r
             WHERE {READABLE}
               AND {ticket_clause}
               AND (:by IS NULL OR r.role = :by)
               AND (:since IS NULL OR r.started_at >= :since)
             ORDER BY r.started_at DESC, r.id DESC"
        ))?;
        let runs = statement
            .query_map(
                named_params! {
                    ":all": readable.all,
                    ":role": readable.role,
                    ":own": readable.own,
                    ":ticket": filter.ticket.map(|t| t.0),
                    ":by": filter.role,
                    ":since": filter.since.map(|at| at.0),
                },
                super::session_log::row_run,
            )?
            .collect::<Result<Vec<SessionRun>, _>>()?;
        Ok(match reader {
            SessionReader::Job { .. } => runs.into_iter().map(as_a_job_reads).collect(),
            _ => runs,
        })
    }

    /// Run `id` and its events from number `from`, of `kind` when given, as
    /// the caller may read them. None when there is no such run; refused
    /// when the caller may not read it. A role's read is counted as a
    /// lookup (`yard activation cost`).
    pub(crate) fn show_session_run(
        &self,
        id: i64,
        from: i64,
        kind: Option<&str>,
    ) -> Result<Option<(SessionRun, Vec<SessionEvent>)>, StoreError> {
        let reader = self.session_reader()?;
        let readable = Readable::of(&reader);
        let exists: bool = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM session_runs WHERE id = ?1)",
            [id],
            |row| row.get(0),
        )?;
        if !exists {
            return Ok(None);
        }
        let run = self
            .conn
            .query_row(
                &format!("SELECT {COLUMNS} FROM session_runs r WHERE r.id = :id AND {READABLE}"),
                named_params! {
                    ":id": id,
                    ":all": readable.all,
                    ":role": readable.role,
                    ":own": readable.own,
                },
                super::session_log::row_run,
            )
            .optional()?;
        let run = run.map(|run| match reader {
            SessionReader::Job { .. } => as_a_job_reads(run),
            _ => run,
        });
        let Some(run) = run else {
            return Err(refused(match &reader {
                SessionReader::Job { ticket } => format!(
                    "run {id} is not one a job of {ticket} may read: only its own ticket's \
                     author-side runs, and none of an outside ticket"
                ),
                _ => format!(
                    "run {id} is in the owner's standing topic with another role: only the \
                     owner and that role read it"
                ),
            }));
        };
        let job = matches!(reader, SessionReader::Job { .. });
        let mut statement = self.conn.prepare(
            "SELECT run, n, at, kind, text, meta FROM session_events
             WHERE run = :run AND n >= :from AND (:kind IS NULL OR kind = :kind)
               AND (:job = 0 OR kind IN ('told', 'said', 'tool')) ORDER BY n",
        )?;
        let events = statement
            .query_map(
                named_params! {":run": id, ":from": from, ":kind": kind, ":job": job},
                |row| {
                    let meta: String = row.get(5)?;
                    Ok(SessionEvent {
                        run: row.get(0)?,
                        n: row.get(1)?,
                        at: Timestamp(row.get(2)?),
                        kind: row.get(3)?,
                        text: row.get(4)?,
                        meta: serde_json::from_str(&meta).unwrap_or(Value::Null),
                    })
                },
            )?
            .map(|event| event.map(|event| if job { for_a_job(event) } else { event }))
            .collect::<Result<Vec<_>, _>>()?;
        if let SessionReader::Role(_) = reader {
            self.record_lookup("session show", events.len())?;
        }
        Ok(Some((run, events)))
    }

    /// The events whose text holds every word of `words`, newest first,
    /// in runs the caller may read, held to `filter`. A job's search reads
    /// only `told`, `said` and a tool's input, never a tool's result.
    pub(crate) fn search_session_log(
        &self,
        words: &str,
        filter: &RunFilter,
    ) -> Result<Vec<SessionHit>, StoreError> {
        let reader = self.session_reader()?;
        self.ticket_filter_allowed(&reader, filter)?;
        let Some(phrases) = fts_query(words) else {
            return Err(StoreError::Lookup("give at least one word".to_string()));
        };
        let job = matches!(reader, SessionReader::Job { .. });
        let (query, column) = match job {
            true => (format!("text : ({phrases})"), 0),
            false => (phrases, -1),
        };
        let readable = Readable::of(&reader);
        let mut statement = self.conn.prepare(&format!(
            "SELECT e.run, e.n, e.kind, r.ticket, r.role, e.at,
                    snippet(session_events_fts, {column}, '[', ']', '…', 24)
             FROM session_events_fts f
             JOIN session_events e ON e.id = f.rowid
             JOIN session_runs r ON r.id = e.run
             WHERE session_events_fts MATCH :query
               AND {READABLE}
               AND (:job = 0 OR e.kind IN ('told', 'said', 'tool'))
               AND (:ticket IS NULL OR r.ticket = :ticket)
               AND (:by IS NULL OR r.role = :by)
               AND (:since IS NULL OR e.at >= :since)
             ORDER BY e.at DESC, e.id DESC
             LIMIT :limit"
        ))?;
        let limit = filter.limit.unwrap_or(SESSION_SEARCH_LIMIT);
        let hits = statement
            .query_map(
                named_params! {
                    ":query": query,
                    ":all": readable.all,
                    ":role": readable.role,
                    ":own": readable.own,
                    ":job": i64::from(job),
                    ":ticket": filter.ticket.map(|t| t.0),
                    ":by": filter.role,
                    ":since": filter.since.map(|at| at.0),
                    ":limit": i64::try_from(limit).unwrap_or(i64::MAX),
                },
                |row| {
                    Ok(SessionHit {
                        run: row.get(0)?,
                        n: row.get(1)?,
                        kind: row.get(2)?,
                        ticket: row.get::<_, Option<i64>>(3)?.map(TicketId),
                        role: row.get(4)?,
                        at: Timestamp(row.get(5)?),
                        snippet: row.get(6)?,
                    })
                },
            )?
            .collect::<Result<_, _>>()?;
        Ok(hits)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::store::testing::{store, ticket};

    /// A build run of `ticket` keyed `key`: told, said, and a tool whose
    /// result alone holds `zebrafile`.
    fn build_run(store: &Store, key: &str) -> i64 {
        let batch = [
            json!({"kind": "told", "at": 1_000, "text": "build the widget"}),
            json!({"kind": "said", "at": 1_001, "text": "I chose the narrow fix"}),
            json!({"kind": "tool", "at": 1_002, "name": "Bash", "text": "{\"command\":\"ls\"}",
                "result": "zebrafile", "failed": true, "left_out": 12, "removed": 2}),
            json!({"kind": "usage", "at": 1_003, "text": "", "input": 5}),
            json!({"kind": "end", "at": 1_004, "status": "DONE", "text": "harness said done"}),
        ];
        store.log_append(key, 0, &batch).unwrap();
        store.session_run(key).unwrap().unwrap().id
    }

    /// An activation of `role` in its standing topic with the owner, with
    /// one `said` event.
    fn standing_topic_run(store: &Store, role: &str, key: &str) -> i64 {
        store
            .conn
            .execute(
                "INSERT INTO sessions (role, kind, key, created_at) VALUES (?1, 'dm', ?2, 0)",
                params![role, format!("dm:{role}")],
            )
            .unwrap();
        let session = store.conn.last_insert_rowid();
        store
            .conn
            .execute(
                "INSERT INTO activations (role, subject_kind, state, key, queued_at, session_id)
                 VALUES (?1, 'post', 'queued', ?2, 0, ?3)",
                params![role, key, session],
            )
            .unwrap();
        store
            .log_append(
                key,
                0,
                &[json!({"kind": "said", "at": 1_000, "text": "the owner's private matter"})],
            )
            .unwrap();
        store.session_run(key).unwrap().unwrap().id
    }

    use rusqlite::params;

    fn caller(store: &mut Store, name: &str, job: Option<&str>) {
        store.caller = Some(name.to_string());
        store.caller_job = job.map(str::to_string);
    }

    fn refused<T: std::fmt::Debug>(result: Result<T, StoreError>) -> String {
        match result {
            Err(StoreError::SessionRefused(why)) => why,
            other => panic!("not refused: {other:?}"),
        }
    }

    #[test]
    fn ticket_list_ignores_other_tickets_runs() {
        use crate::store::testing::count_operation;
        let (mut store, _) = store();
        let own = ticket(&store, "own", &[]);
        let other = ticket(&store, "other", &[]);
        let expected = build_run(&store, &format!("t-{}-build-1-1", own.id.0));
        let filter = RunFilter {
            ticket: Some(own.id),
            ..RunFilter::default()
        };
        for n in 0..10 {
            build_run(&store, &format!("t-{}-build-{}-1", other.id.0, n + 10));
        }
        let counter = count_operation(&mut store);
        let runs = store.list_session_runs(&filter).unwrap();
        let small = counter.taken();
        drop(counter);
        assert_eq!(runs.iter().map(|r| r.id).collect::<Vec<_>>(), [expected]);
        for n in 10..100 {
            build_run(&store, &format!("t-{}-build-{}-1", other.id.0, n + 10));
        }
        let counter = count_operation(&mut store);
        let runs = store.list_session_runs(&filter).unwrap();
        let big = counter.taken();
        assert_eq!(runs.iter().map(|r| r.id).collect::<Vec<_>>(), [expected]);
        assert_eq!(small.selects, big.selects);
        assert!(big.steps * 5 <= small.steps * 6, "{small:?} vs {big:?}");
        assert_eq!(
            store
                .list_session_runs(&RunFilter::default())
                .unwrap()
                .len(),
            101
        );
    }

    /// A role reads a lane's run whole, tool results and all.
    #[test]
    fn a_role_reads_a_lanes_run() {
        let (mut store, _) = store();
        let t = ticket(&store, "t", &[]);
        let run = build_run(&store, &format!("t-{}-build-100-1", t.id.0));
        caller(&mut store, "flywheel", None);
        let runs = store.list_session_runs(&RunFilter::default()).unwrap();
        assert_eq!(runs.iter().map(|r| r.id).collect::<Vec<_>>(), [run]);
        let (_, events) = store.show_session_run(run, 0, None).unwrap().unwrap();
        assert_eq!(events.len(), 5);
        assert_eq!(events[2].meta["result"], "zebrafile");
        let hits = store
            .search_session_log("zebrafile", &RunFilter::default())
            .unwrap();
        assert_eq!((hits[0].run, hits[0].n), (run, 2));
        // `--kind` and `--from` narrow what is shown.
        let (_, said) = store
            .show_session_run(run, 0, Some("said"))
            .unwrap()
            .unwrap();
        assert_eq!(said.len(), 1);
        let (_, late) = store.show_session_run(run, 3, None).unwrap().unwrap();
        assert_eq!(late.iter().map(|e| e.n).collect::<Vec<_>>(), [3, 4]);
    }

    /// A run in the owner's standing topic with a role is read by the owner
    /// and that role; another role is refused its `show`, and its list and
    /// search leave it out.
    #[test]
    fn a_role_is_refused_another_roles_standing_topic_run() {
        let (mut store, _) = store();
        let private = standing_topic_run(&store, "surveyor", "t-0-activation-5-9");
        let t = ticket(&store, "t", &[]);
        let open = build_run(&store, &format!("t-{}-build-100-1", t.id.0));
        caller(&mut store, "flywheel", None);
        let why = refused(store.show_session_run(private, 0, None));
        assert!(why.contains("standing topic"), "{why}");
        let runs = store.list_session_runs(&RunFilter::default()).unwrap();
        assert_eq!(runs.iter().map(|r| r.id).collect::<Vec<_>>(), [open]);
        let listed = store
            .list_session_runs(&RunFilter {
                role: Some("surveyor".to_string()),
                ..RunFilter::default()
            })
            .unwrap();
        assert!(listed.is_empty());
        assert!(
            store
                .search_session_log("private matter", &RunFilter::default())
                .unwrap()
                .is_empty()
        );
        for name in ["surveyor", "owner"] {
            caller(&mut store, name, None);
            let (run, events) = store.show_session_run(private, 0, None).unwrap().unwrap();
            assert_eq!(run.role.as_deref(), Some("surveyor"));
            assert_eq!(events.len(), 1);
            assert_eq!(
                store
                    .search_session_log("private matter", &RunFilter::default())
                    .unwrap()
                    .len(),
                1
            );
        }
    }

    /// A helper job started in a role's standing topic with the owner is
    /// read as its parent activation is: another role is refused it.
    #[test]
    fn a_helper_in_a_standing_topic_is_read_as_its_parent_is() {
        let (mut store, _) = store();
        let parent = standing_topic_run(&store, "surveyor", "t-0-activation-5-9");
        let parent_id: i64 = store
            .conn
            .query_row(
                "SELECT id FROM activations WHERE key = 't-0-activation-5-9'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let key = "t-0-helper-7-3";
        store
            .conn
            .execute(
                "INSERT INTO jobs (parent, kind, key, started_at) VALUES (?1, 'helper', ?2, 0)",
                params![parent_id, key],
            )
            .unwrap();
        store
            .log_append(
                key,
                0,
                &[json!({"kind": "said", "at": 1_000, "text": "the owner's private matter"})],
            )
            .unwrap();
        let helper = store.session_run(key).unwrap().unwrap();
        assert_eq!(helper.role.as_deref(), Some("surveyor"));
        caller(&mut store, "flywheel", None);
        for run in [parent, helper.id] {
            let why = refused(store.show_session_run(run, 0, None));
            assert!(why.contains("standing topic"), "{why}");
        }
        assert!(
            store
                .list_session_runs(&RunFilter::default())
                .unwrap()
                .is_empty()
        );
        assert!(
            store
                .search_session_log("private matter", &RunFilter::default())
                .unwrap()
                .is_empty()
        );
        caller(&mut store, "surveyor", None);
        assert!(
            store
                .show_session_run(helper.id, 0, None)
                .unwrap()
                .is_some()
        );
    }

    /// A build job reads its ticket's earlier build run, with each tool's
    /// name and input and nothing of its result, and none of `usage` or
    /// `end`; another ticket's run is refused.
    #[test]
    fn a_build_job_reads_its_tickets_earlier_build_without_tool_results() {
        let (mut store, _) = store();
        let own = ticket(&store, "own", &[]);
        let other = ticket(&store, "other", &[]);
        let earlier = build_run(&store, &format!("t-{}-build-100-1", own.id.0));
        let review = build_run(&store, &format!("t-{}-review-110-2", own.id.0));
        let elsewhere = build_run(&store, &format!("t-{}-build-120-3", other.id.0));
        let me = format!("t-{}-build-200-4", own.id.0);
        caller(&mut store, &format!("lane:{}", own.id), Some(&me));

        let (_, events) = store.show_session_run(earlier, 0, None).unwrap().unwrap();
        let kinds: Vec<&str> = events.iter().map(|e| e.kind.as_str()).collect();
        assert_eq!(kinds, ["told", "said", "tool"]);
        assert_eq!(events[2].text, "{\"command\":\"ls\"}");
        assert_eq!(events[2].meta, json!({"name": "Bash"}));
        // The count of secrets removed may come from a result: not shown.
        assert_eq!(
            store
                .show_session_run(earlier, 0, None)
                .unwrap()
                .unwrap()
                .0
                .removed,
            0
        );
        let runs = store.list_session_runs(&RunFilter::default()).unwrap();
        assert!(runs.iter().all(|r| r.removed == 0));

        let why = refused(store.show_session_run(elsewhere, 0, None));
        assert!(why.contains(&own.id.to_string()), "{why}");
        // The review side of its own ticket is not its to read either.
        refused(store.show_session_run(review, 0, None));
        // Naming another ticket asks for what it may not read.
        refused(store.list_session_runs(&RunFilter {
            ticket: Some(other.id),
            ..RunFilter::default()
        }));
        refused(store.search_session_log(
            "widget",
            &RunFilter {
                ticket: Some(other.id),
                ..RunFilter::default()
            },
        ));
        // Without a filter the rest are left out.
        let runs = store.list_session_runs(&RunFilter::default()).unwrap();
        assert_eq!(runs.iter().map(|r| r.id).collect::<Vec<_>>(), [earlier]);
        let hits = store
            .search_session_log("widget", &RunFilter::default())
            .unwrap();
        assert_eq!(hits.iter().map(|h| h.run).collect::<Vec<_>>(), [earlier]);
    }

    #[test]
    fn a_build_job_sees_neither_the_reviewers_events_nor_a_tools_action() {
        let (mut store, _) = store();
        let t = ticket(&store, "t", &[]);
        let key = format!("t-{}-build-100-1", t.id.0);
        let batch = [
            json!({"kind": "tool", "at": 1, "name": "Bash", "text": "{}", "action": "a1"}),
            json!({"kind": "permission", "at": 2, "text": "deletes data", "action": "a1",
                "decision": "deny", "decided_by": "reviewer"}),
            json!({"kind": "reviewer_usage", "at": 3, "action": "a1", "cost": 0.5}),
        ];
        store.log_append(&key, 0, &batch).unwrap();
        let run = store.session_run(&key).unwrap().unwrap().id;

        let (_, all) = store.show_session_run(run, 0, None).unwrap().unwrap();
        assert_eq!(all.len(), 3);
        assert_eq!(all[0].meta["action"], "a1");

        let me = format!("t-{}-build-200-2", t.id.0);
        caller(&mut store, &format!("lane:{}", t.id), Some(&me));
        let (_, events) = store.show_session_run(run, 0, None).unwrap().unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].meta, json!({"name": "Bash"}));
        for kind in ["permission", "reviewer_usage"] {
            let (_, events) = store.show_session_run(run, 0, Some(kind)).unwrap().unwrap();
            assert!(events.is_empty(), "{kind}");
        }
        assert!(
            store
                .search_session_log("deletes", &RunFilter::default())
                .unwrap()
                .is_empty()
        );
    }

    /// A job's search does not match text that is only in a tool's result,
    /// nor the `end` event's text.
    #[test]
    fn a_jobs_search_does_not_match_a_tools_result() {
        let (mut store, _) = store();
        let t = ticket(&store, "t", &[]);
        build_run(&store, &format!("t-{}-build-100-1", t.id.0));
        let me = format!("t-{}-fix-200-2", t.id.0);
        caller(&mut store, &format!("lane:{}", t.id), Some(&me));
        for words in ["zebrafile", "harness said"] {
            assert!(
                store
                    .search_session_log(words, &RunFilter::default())
                    .unwrap()
                    .is_empty(),
                "{words}"
            );
        }
        let hits = store
            .search_session_log("ls", &RunFilter::default())
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].kind, "tool");
    }

    /// A review, verify or behaviour job, a lane token that names no job,
    /// a worker, and a helper job, which has no token, read nothing.
    #[test]
    fn a_review_job_and_a_helper_job_are_refused() {
        let (mut store, _) = store();
        let t = ticket(&store, "t", &[]);
        let run = build_run(&store, &format!("t-{}-build-100-1", t.id.0));
        let lane = format!("lane:{}", t.id);
        let review_jobs = ["review", "verify", "review-behaviour"]
            .map(|kind| format!("t-{}-{kind}-200-2", t.id.0));
        let mut callers: Vec<(String, Option<String>)> = review_jobs
            .iter()
            .map(|job| (lane.clone(), Some(job.clone())))
            .collect();
        callers.push((lane.clone(), None));
        // A build job's key presented with another ticket's lane token.
        callers.push((
            "lane:t-999".to_string(),
            Some(format!("t-{}-build-1-1", t.id.0)),
        ));
        callers.push(("worker:box".to_string(), None));
        callers.push(("worker:review".to_string(), None));
        // A helper job runs with no token: yardd names it by its uid.
        callers.push(("uid:1001".to_string(), None));
        for (name, job) in callers {
            caller(&mut store, &name, job.as_deref());
            refused(store.show_session_run(run, 0, None));
            refused(store.list_session_runs(&RunFilter::default()));
            refused(store.search_session_log("widget", &RunFilter::default()));
        }
    }

    /// No job reads a run of an `outside` ticket, its own included; the
    /// owner and a role do.
    #[test]
    fn no_job_reads_a_run_of_an_outside_ticket() {
        let (mut store, _) = store();
        let t = ticket(&store, "t", &[]);
        store
            .conn
            .execute("UPDATE tickets SET outside = 1 WHERE id = ?1", [t.id.0])
            .unwrap();
        let run = build_run(&store, &format!("t-{}-build-100-1", t.id.0));
        assert!(
            store
                .session_run(&format!("t-{}-build-100-1", t.id.0))
                .unwrap()
                .unwrap()
                .outside
        );
        let me = format!("t-{}-build-200-2", t.id.0);
        caller(&mut store, &format!("lane:{}", t.id), Some(&me));
        refused(store.show_session_run(run, 0, None));
        refused(store.list_session_runs(&RunFilter {
            ticket: Some(t.id),
            ..RunFilter::default()
        }));
        assert!(
            store
                .list_session_runs(&RunFilter::default())
                .unwrap()
                .is_empty()
        );
        assert!(
            store
                .search_session_log("widget", &RunFilter::default())
                .unwrap()
                .is_empty()
        );
        // A ticket marked outside after its run was stored is read by no job.
        let later = ticket(&store, "later", &[]);
        let before = build_run(&store, &format!("t-{}-build-300-3", later.id.0));
        store
            .conn
            .execute("UPDATE tickets SET outside = 1 WHERE id = ?1", [later.id.0])
            .unwrap();
        let me = format!("t-{}-build-400-4", later.id.0);
        caller(&mut store, &format!("lane:{}", later.id), Some(&me));
        refused(store.show_session_run(before, 0, None));
        for name in ["owner", "flywheel"] {
            caller(&mut store, name, None);
            assert!(store.show_session_run(run, 0, None).unwrap().is_some());
        }
    }

    /// A role's `show` is counted as a lookup; a missing run is None.
    #[test]
    fn a_roles_show_is_counted_and_a_missing_run_is_none() {
        let (mut store, _) = store();
        let t = ticket(&store, "t", &[]);
        let run = build_run(&store, &format!("t-{}-build-100-1", t.id.0));
        caller(&mut store, "flywheel", None);
        assert!(store.show_session_run(run + 50, 0, None).unwrap().is_none());
        store.show_session_run(run, 0, None).unwrap();
        let counted: i64 = store
            .conn
            .query_row(
                "SELECT rows FROM lookups WHERE role = 'flywheel' AND kind = 'session_show'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(counted, 5);
    }
}
