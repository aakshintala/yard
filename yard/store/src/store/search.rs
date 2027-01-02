//! Looking things up (`docs/design/roles.md`, section 10; ticket R18):
//! `yard search`, full-text search over the text of posts, decisions,
//! journal lines, lessons and commitments, and `yard query`, one read-only
//! `SELECT` over the tables [`QUERY_TABLES`] lists.
//!
//! The index, `search_text`, is kept by triggers in the transaction of each
//! write (migration `202612071602_search`). A query runs on a connection of
//! its own, opened read-only, under an authorizer that allows a `SELECT` and
//! reads of the listed tables and refuses everything else. A role's journal
//! lines are its own: a role's search shows only its own, and its query
//! reads `journal` only through the view `journal_own`. Its query reads
//! `decisions` through a view of that name, without the words of a
//! recorder-only record another role wrote (identities.md section 4a).
//! Figures no listed table holds have views of their own (`figures`).
//! A query's `'t-N'` compared with a ticket id reads as `N` (`ticket_ids`).
//!
//! Edit it for: What can be searched or queried (`docs/design/roles.md`,
//! section 10).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use rusqlite::types::ValueRef;
use rusqlite::{Connection, OpenFlags, params};
use serde::Serialize;

mod figures;
mod ticket_ids;

use self::figures::FIGURE_VIEWS;
use super::{Store, StoreError};
use crate::values::ids::{TicketId, Timestamp};

/// The rows a search returns unless told otherwise.
pub const SEARCH_LIMIT: usize = 50;

/// The most rows a query returns.
pub const QUERY_ROWS: usize = 500;

/// The longest a query may run.
pub const QUERY_TIME: Duration = Duration::from_secs(5);

/// The most one query may take: its time and the rows it returns.
#[derive(Debug, Clone, Copy)]
pub struct QueryLimits {
    pub time: Duration,
    pub rows: usize,
}

/// How long a `count:` commitment's query may run.
const COUNT_TIME: Duration = Duration::from_secs(1);

/// The tables `yard query` reads, as section 10 lists them. A table the
/// store does not have yet is left out of `--schema` and refused as unknown.
pub const QUERY_TABLES: &[&str] = &[
    "posts",
    "topics",
    "decisions",
    "events",
    "tickets",
    "commitments",
    "lessons",
    "journal",
    "activations",
    "sessions",
    "misses",
    "session_runs",
    "session_events",
    "reviews",
    "findings",
    "jobs",
    "github_call_log",
];

/// Query-only aliases: (table, accepted name, source expression).
const QUERY_ALIASES: &[(&str, &str, &str)] = &[
    ("posts", "text", "body"),
    ("posts", "ticket_id", "ticket"),
    ("posts", "created_at", "at"),
    ("posts", "author", "sender"),
    ("posts", "from_role", "sender"),
    ("posts", "recipient", "addressee"),
    ("posts", "topic_id", "topic"),
    ("events", "id", "seq"),
    ("events", "ticket", "ticket_id"),
    ("events", "kind", "name"),
    ("events", "type", "name"),
    ("events", "data", "payload"),
    ("events", "body", "payload"),
    ("events", "ts", "at"),
    ("events", "created_at", "at"),
    (
        "jobs",
        "ticket",
        "CASE WHEN key GLOB 't-[0-9]*-*' AND substr(key, 3, instr(substr(key, 3), '-') - 1) NOT GLOB '*[^0-9]*' THEN CAST(substr(key, 3, instr(substr(key, 3), '-') - 1) AS INTEGER) END",
    ),
    (
        "jobs",
        "ticket_id",
        "CASE WHEN key GLOB 't-[0-9]*-*' AND substr(key, 3, instr(substr(key, 3), '-') - 1) NOT GLOB '*[^0-9]*' THEN CAST(substr(key, 3, instr(substr(key, 3), '-') - 1) AS INTEGER) END",
    ),
    ("jobs", "status", "state"),
    ("jobs", "finished_at", "ended_at"),
    ("tickets", "status", "state"),
    ("tickets", "issue", "github_issue"),
    ("tickets", "number", "id"),
    (
        "activations",
        "subject",
        "subject_kind || CASE WHEN subject_id IS NULL THEN '' ELSE ':' || subject_id END",
    ),
    ("decisions", "ticket", "ticket_id"),
    ("decisions", "body", "text"),
    ("decisions", "created_at", "at"),
    ("findings", "text", "body"),
    ("findings", "status", "state"),
    ("reviews", "ticket", "ticket_id"),
    ("journal_own", "ticket_id", "ticket"),
];

/// Columns of a listed table that `yard query` reads as NULL: the review
/// worker's launch nonce, which proves a review's answer came from its
/// order (`docs/design/identities.md`), is not for a reader to copy.
pub const BLANKED_COLUMNS: &[(&str, &str)] = &[("jobs", "review_nonce")];

/// Tables that hold who may act and how: tokens, sign-ins, passkeys and the
/// audit of them. Never listed; named in the refusal.
pub const IDENTITY_TABLES: &[&str] = &[
    "tokens",
    "audit",
    "counters",
    "console_sessions",
    "owner_writes",
    "owner_credentials",
    "owner_enrolments",
    "webauthn_challenges",
    "app_requests",
    "app_approvals",
];

/// The view a role's query reads its own journal lines through.
pub const JOURNAL_VIEW: &str = "journal_own";

/// The views a role's query reads the session log through: every run but
/// one in the owner's standing topic with another role, and their events
/// (harness.md section 3).
pub const SESSION_RUNS_VIEW: &str = "session_runs_readable";
pub const SESSION_EVENTS_VIEW: &str = "session_events_readable";

/// The tables a role reads only through a view, and the view.
const GUARDED: [(&str, &str); 4] = [
    ("journal", JOURNAL_VIEW),
    ("session_runs", SESSION_RUNS_VIEW),
    ("session_events", SESSION_EVENTS_VIEW),
    ("decisions", DECISIONS_VIEW),
];

/// The view a role's query reads `decisions` through: it has the table's
/// name, so a query names the table as before.
const DECISIONS_VIEW: &str = "decisions";

/// What another role reads of a recorder-only record: which record it is
/// and who may act on it. `text` reads as the note that says so, and every
/// other column as NULL, one added later included.
const RECORDER_ONLY_SHOWS: &[&str] = &[
    "id",
    "ticket_id",
    "topic",
    "n",
    "kind",
    "recorded_by",
    "recorder_only",
];

/// The columns of `decisions` as `role`'s query selects them.
fn decision_columns(conn: &Connection, role: &str) -> Result<String, StoreError> {
    let columns: Vec<String> = conn
        .prepare("SELECT name FROM pragma_table_info('decisions') ORDER BY cid")?
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    let note = format!(
        "replace({}, '{{}}', recorded_by)",
        quoted(&super::recorder_only_note("{}"))
    );
    let withheld = format!("recorder_only AND recorded_by IS NOT {}", quoted(role));
    let shown: Vec<String> = columns
        .iter()
        .map(|column| match column.as_str() {
            shown if RECORDER_ONLY_SHOWS.contains(&shown) => format!("\"{shown}\""),
            "text" => format!("CASE WHEN {withheld} THEN {note} ELSE text END AS text"),
            other => {
                format!("CASE WHEN {withheld} THEN NULL ELSE \"{other}\" END AS \"{other}\"")
            }
        })
        .collect();
    Ok(shown.join(", "))
}

/// The kinds of record `yard search` reads.
pub const SEARCH_KINDS: &[&str] = &["post", "decision", "journal", "lesson", "commitment"];

/// What `yard search` reads.
#[derive(Debug, Clone, Default)]
pub struct SearchFilter {
    /// One of [`SEARCH_KINDS`].
    pub kind: Option<String>,
    /// Records written by this role: a post's sender, a decision's maker.
    pub role: Option<String>,
    pub ticket: Option<TicketId>,
    /// Records written at or after this time.
    pub since: Option<Timestamp>,
    /// At most this many; [`SEARCH_LIMIT`] when None.
    pub limit: Option<usize>,
}

/// One record a search found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SearchHit {
    pub kind: String,
    /// `P-12`, `D-3-1`, `J-4`, `L-5` or `C-6`.
    pub name: String,
    pub role: Option<String>,
    pub ticket: Option<TicketId>,
    pub at: Timestamp,
    /// The matched text, each word found in `[` `]`.
    pub snippet: String,
}

/// What a query returned.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct QueryRows {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<serde_json::Value>>,
    /// More rows matched than the query's limit ([`QUERY_ROWS`] for
    /// `yard query`); only the first are shown.
    pub more: bool,
    /// The row and column of each cell that `rows` cannot give as it is: a
    /// REAL with no JSON number (an infinity) reads as null there, and a BLOB
    /// as a text with its size.
    #[serde(skip)]
    pub inexact: Vec<(usize, usize)>,
}

/// One table `yard query` reads and its columns.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct QueryTable {
    pub name: String,
    pub columns: Vec<String>,
}

impl QueryTable {
    /// The table as `yard query --schema` and a failed query print it.
    pub fn line(&self) -> String {
        format!("{}: {}", self.name, self.columns.join(", "))
    }
}

/// How the refusal of a table that is neither listed, guarded nor an
/// identity table ends: the one refusal the list of tables follows.
const NOT_LISTED: &str = "is not a table yard query reads; `yard query --schema` lists them";

/// The one line that names every table of `tables`.
fn table_list(tables: &[QueryTable]) -> String {
    let names: Vec<&str> = tables.iter().map(|table| table.name.as_str()).collect();
    format!("tables: {}", names.join(", "))
}

/// The lines that follow SQLite's `error` on `sql` when it is an unknown
/// table (the list of tables) or an unknown column (the columns of each
/// table `sql` names as a whole word, or the list when it names none).
/// `tables` is what `--schema` shows this caller, so no other name is given.
fn real_names(error: &rusqlite::Error, sql: &str, tables: &[QueryTable]) -> Option<String> {
    let message = match error {
        rusqlite::Error::SqlInputError { msg, .. } => msg,
        rusqlite::Error::SqliteFailure(_, Some(msg)) => msg,
        _ => return None,
    };
    if message.starts_with("no such table: ") {
        return Some(table_list(tables));
    }
    if !message.starts_with("no such column: ") {
        return None;
    }
    let words: HashSet<String> = sql
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .map(str::to_ascii_lowercase)
        .collect();
    let named: Vec<String> = tables
        .iter()
        .filter(|table| words.contains(&table.name))
        .map(QueryTable::line)
        .collect();
    Some(match named.is_empty() {
        true => table_list(tables),
        false => named.join("\n"),
    })
}

/// `words` as an FTS5 query: each word a quoted phrase, all required, so
/// no word is read as FTS5 syntax.
pub(super) fn fts_query(words: &str) -> Option<String> {
    let phrases: Vec<String> = words
        .split_whitespace()
        .map(|word| format!("\"{}\"", word.replace('"', "\"\"")))
        .collect();
    (!phrases.is_empty()).then(|| phrases.join(" "))
}

fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

/// A name no query can guess, for the view under `journal_own`: the
/// authorizer allows a read of `journal` only from inside it. A view is
/// told apart by its name alone, and a query may give a subquery any name
/// (`WITH journal_own AS (SELECT * FROM journal)`), so the name that
/// unlocks the read must be one the query cannot write.
fn hidden_view(view: &str) -> Result<String, StoreError> {
    use ring::rand::SecureRandom;
    let mut bytes = [0u8; 16];
    ring::rand::SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| StoreError::Lookup("no random bytes for the query's view".to_string()))?;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    Ok(format!("{view}_{hex}"))
}

/// The hidden view of each table of [`GUARDED`], in its order, then those of
/// `github_calls` and `quota_readings`: the only view a read of that table is allowed from.
type Hidden = [String; 6];

/// Why the authorizer refused `action`, or None when it allows it.
/// `journal_reader` is the role a caller's journal and session log reads
/// are held to; None reads any row. `hidden` holds the views only through
/// which such a caller reads each table of [`GUARDED`].
///
/// `stored` is every table and view name in the store's schemas, in lower
/// case: a name read in no database that is not one of them is a CTE.
fn refused(
    context: &AuthContext<'_>,
    journal_reader: Option<&str>,
    hidden: &Hidden,
    stored: &HashSet<String>,
) -> Option<String> {
    let only = "yard query runs one SELECT and nothing else";
    match context.action {
        AuthAction::Select | AuthAction::Recursive => None,
        AuthAction::Function { function_name } => {
            match function_name.eq_ignore_ascii_case("load_extension") {
                true => Some(format!("the function {function_name} is refused")),
                false => None,
            }
        }
        AuthAction::Read {
            table_name,
            column_name,
        } => {
            let table = table_name.to_ascii_lowercase();
            let db = context.database_name;
            // The views of the guarded tables, which the connection defined.
            let view = GUARDED.iter().any(|(_, view)| table == *view) || hidden.contains(&table);
            if (view && db.is_none_or(|db| db == "temp"))
                || (db == Some("temp") && QUERY_ALIASES.iter().any(|(name, _, _)| *name == table))
            {
                return None;
            }
            if db.is_none_or(|db| db == "temp") && FIGURE_VIEWS.iter().any(|v| table == v.name) {
                return None;
            }
            if table == "quota_readings" && context.accessor == Some(hidden[5].as_str()) {
                return None;
            }
            if table == "github_calls" {
                return match context.accessor {
                    Some(accessor) if accessor == hidden[4] => None,
                    _ => Some("github_calls is readable only through github_call_log".to_string()),
                };
            }
            if table == "github_call_log" && db == Some("temp") {
                return None;
            }
            if let Some(db) = db.filter(|db| *db != "main") {
                return Some(format!(
                    "{db}.{table_name} is refused: yard query reads only the store's listed tables"
                ));
            }
            if IDENTITY_TABLES.contains(&table.as_str()) {
                return Some(format!(
                    "{table_name} is an identity table: yard query never reads it"
                ));
            }
            if let Some(at) = GUARDED.iter().position(|(guarded, _)| table == *guarded) {
                let view = GUARDED[at].1;
                let what = match at {
                    0 => "journal lines",
                    3 => "decisions",
                    _ => "the session log",
                };
                return match (journal_reader, context.accessor) {
                    (None, _) => None,
                    (Some(_), Some(accessor)) if accessor == hidden[at] => None,
                    // A query that names no column of `decisions` (a count, a
                    // join on nothing) reads no word of it, and the view holds
                    // every row, so the count tells a role nothing new.
                    (Some(_), None) if at == 3 && column_name.is_empty() => None,
                    (Some(_), _) => Some(format!(
                        "a role reads {what} only through the view {view}, \
                         which holds what it may read: SELECT … FROM {view}"
                    )),
                };
            }
            // A recursive CTE's own name is read as a table in no database;
            // what it reads is checked where it reads it.
            let cte = db.is_none() && !stored.contains(&table);
            match QUERY_TABLES.contains(&table.as_str()) || cte {
                true => None,
                false => Some(format!("{table_name} {NOT_LISTED}")),
            }
        }
        AuthAction::Insert { .. } => Some(format!("INSERT is refused: {only}")),
        AuthAction::Update { .. } => Some(format!("UPDATE is refused: {only}")),
        AuthAction::Delete { .. } => Some(format!("DELETE is refused: {only}")),
        AuthAction::Pragma { pragma_name, .. } => {
            Some(format!("PRAGMA {pragma_name} is refused: {only}"))
        }
        AuthAction::Attach { .. } => Some(format!("ATTACH is refused: {only}")),
        AuthAction::Detach { .. } => Some(format!("DETACH is refused: {only}")),
        AuthAction::Transaction { .. } | AuthAction::Savepoint { .. } => {
            Some(format!("a transaction is refused: {only}"))
        }
        _ => Some(format!("{:?} is refused: {only}", context.action)),
    }
}

fn json_value(value: ValueRef<'_>) -> serde_json::Value {
    match value {
        ValueRef::Null => serde_json::Value::Null,
        ValueRef::Integer(n) => n.into(),
        ValueRef::Real(x) => serde_json::Number::from_f64(x)
            .map(serde_json::Value::Number)
            .unwrap_or(serde_json::Value::Null),
        ValueRef::Text(text) => String::from_utf8_lossy(text).into_owned().into(),
        ValueRef::Blob(blob) => format!("<{} bytes>", blob.len()).into(),
    }
}

impl Store {
    /// The role a caller's lookups are held to and counted for: a role
    /// reads only its own journal lines, the owner and admin any. A store
    /// with no caller is the CLI's own, opened by admin. A lane, a worker
    /// or a stranger is refused (section 10: only a role's or the owner's
    /// token may look things up).
    fn lookup_reader(&self, command: &str) -> Result<Option<String>, StoreError> {
        match self.caller.as_deref() {
            None | Some(super::OWNER | "admin") => Ok(None),
            Some(name) if name.contains(':') => Err(StoreError::Lookup(format!(
                "{name} may not run yard {command}: only a role, the owner or admin may"
            ))),
            Some(role) => Ok(Some(role.to_string())),
        }
    }

    /// Count a lookup a role ran, with the rows it returned, for
    /// `yard activation cost`. The owner's and admin's are not counted.
    pub fn record_lookup(&self, kind: &str, rows: usize) -> Result<(), StoreError> {
        let Some(role) = self.lookup_reader(kind)? else {
            return Ok(());
        };
        if self.unconfirmed_deploy()?.is_some() {
            return Ok(());
        }
        let activation = self.activation.as_ref().map(|(id, _)| *id);
        self.conn.execute(
            "INSERT INTO lookups (role, activation, kind, rows, at) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                role,
                activation,
                kind.replace(' ', "_"),
                rows as i64,
                self.now().0
            ],
        )?;
        Ok(())
    }

    /// The records whose text holds every word of `words`, newest first,
    /// held to `filter`. A role's caller finds only its own journal lines.
    pub fn search(&self, words: &str, filter: &SearchFilter) -> Result<Vec<SearchHit>, StoreError> {
        let reader = self.lookup_reader("search")?;
        let result = self.search_as(reader, words, filter);
        // A search that fails is counted too, as one that found nothing.
        self.record_lookup("search", result.as_ref().map_or(0, Vec::len))?;
        result
    }

    fn search_as(
        &self,
        reader: Option<String>,
        words: &str,
        filter: &SearchFilter,
    ) -> Result<Vec<SearchHit>, StoreError> {
        if let Some(kind) = &filter.kind
            && !SEARCH_KINDS.contains(&kind.as_str())
        {
            return Err(StoreError::Lookup(format!(
                "{kind} is not a kind search reads: {}",
                SEARCH_KINDS.join(", ")
            )));
        }
        let Some(query) = fts_query(words) else {
            return Err(StoreError::Lookup("give at least one word".to_string()));
        };
        let limit = filter.limit.unwrap_or(SEARCH_LIMIT);
        let mut statement = self.conn.prepare(
            "SELECT kind, name, role, ticket, at, snippet(search_text, 0, '[', ']', '…', 24)
             FROM search_text
             WHERE search_text MATCH ?1
               AND (?2 IS NULL OR kind = ?2)
               AND (?3 IS NULL OR role = ?3)
               AND (?4 IS NULL OR ticket = ?4)
               AND (?5 IS NULL OR at >= ?5)
               AND (?6 IS NULL OR kind != 'journal' OR role = ?6)
               AND (?6 IS NULL OR kind != 'decision' OR role IS ?6
                    OR NOT EXISTS (SELECT 1 FROM decisions d
                                   WHERE d.id * 8 + 2 = search_text.rowid AND d.recorder_only))
             ORDER BY at DESC, rowid DESC
             LIMIT ?7",
        )?;
        let hits: Vec<SearchHit> = statement
            .query_map(
                params![
                    query,
                    filter.kind,
                    filter.role,
                    filter.ticket.map(|ticket| ticket.0),
                    filter.since.map(|at| at.0),
                    reader,
                    limit as i64
                ],
                |row| {
                    Ok(SearchHit {
                        kind: row.get(0)?,
                        name: row.get(1)?,
                        role: row.get(2)?,
                        ticket: row.get::<_, Option<i64>>(3)?.map(TicketId),
                        at: Timestamp(row.get(4)?),
                        snippet: row.get(5)?,
                    })
                },
            )?
            .collect::<Result<_, _>>()?;
        Ok(hits)
    }

    fn query_path(&self) -> Result<String, StoreError> {
        self.conn
            .path()
            .filter(|path| !path.is_empty())
            .map(str::to_string)
            .ok_or_else(|| StoreError::Lookup("the store is not a file: no query runs".into()))
    }

    /// [`count_at`] on this store's file.
    pub(super) fn count_as(&self, role: &str, sql: &str) -> Result<i64, StoreError> {
        count_at(Path::new(&self.query_path()?), role, sql)
    }

    /// The store's file, for a count check to open.
    pub fn count_path(&self) -> Result<PathBuf, StoreError> {
        self.query_path().map(PathBuf::from)
    }

    /// The tables `yard query` reads that the store has, with their
    /// columns. A role sees `journal` as the view it reads it through.
    pub fn query_schema(&self) -> Result<Vec<QueryTable>, StoreError> {
        let reader = self.lookup_reader("query")?;
        schema_on(&self.conn, reader.as_deref())
    }

    /// Run `sql`, one `SELECT`, on a read-only connection of its own under
    /// the authorizer of section 10: at most [`QUERY_ROWS`] rows and
    /// [`QUERY_TIME`]. Any other statement, a second statement, an
    /// unlisted or identity table, and a role's read of `journal` other
    /// than through `journal_own` are refused with the reason. An unknown
    /// column or table is answered with the real names after the error.
    pub fn query(&self, sql: &str) -> Result<QueryRows, StoreError> {
        self.query_within(
            sql,
            QueryLimits {
                time: QUERY_TIME,
                rows: QUERY_ROWS,
            },
        )
    }

    /// `query` with its limits given. The statement runs on a thread of its
    /// own and the caller waits at most `limits.time` by the clock: a built-in
    /// function (`trim`, `printf`) spends its time inside one VM step, where
    /// no progress handler or interrupt reaches, so the wait, not the
    /// statement, enforces the deadline. A statement past it is abandoned
    /// and its result is never read. A lookup that fails is
    /// counted, as one that returned no rows.
    pub fn query_within(&self, sql: &str, limits: QueryLimits) -> Result<QueryRows, StoreError> {
        let reader = self.lookup_reader("query")?;
        let result = run_timed(self.query_path()?, reader, sql, limits);
        let counted = result.as_ref().map_or(0, |rows| rows.rows.len());
        self.record_lookup("query", counted)?;
        result
    }

    /// `query_within`, read as `role`'s `yard query` would read it, whoever
    /// the caller is, and counted as no lookup: a posted page is filled with
    /// its role's rights, and one that is refused writes nothing.
    pub fn query_as(
        &self,
        role: &str,
        sql: &str,
        limits: QueryLimits,
    ) -> Result<QueryRows, StoreError> {
        run_timed(self.query_path()?, Some(role.to_string()), sql, limits)
    }
}

/// The number a `count:` commitment's `sql` returns from the store at
/// `path`, read as `role`'s `yard query` would read it, whoever the caller
/// is, in at most [`COUNT_TIME`]. It must be one row of one whole number;
/// NULL is 0. A statement past the time is abandoned on its thread, so a
/// caller that goes on checking runs this in a process it then ends
/// (`yard count-check`).
pub fn count_at(path: &Path, role: &str, sql: &str) -> Result<i64, StoreError> {
    let path = path.to_string_lossy().into_owned();
    let result = run_timed(
        path,
        Some(role.to_string()),
        sql,
        QueryLimits {
            time: COUNT_TIME,
            rows: QUERY_ROWS,
        },
    )?;
    let number = match (result.rows.as_slice(), result.columns.len(), result.more) {
        ([row], 1, false) => match &row[0] {
            serde_json::Value::Null if result.inexact.is_empty() => Some(0),
            value => value.as_i64(),
        },
        _ => None,
    };
    number.ok_or_else(|| {
        StoreError::Count("--query must return one row with one whole number".to_string())
    })
}

/// `sql` run on the store at `path` as `role`'s `yard query` would run it,
/// whoever the caller is, within `limits`. No lookup is recorded, and no
/// connection of the caller's is used, so a slow statement holds nothing.
pub fn query_at(
    path: &Path,
    role: &str,
    sql: &str,
    limits: QueryLimits,
) -> Result<QueryRows, StoreError> {
    let path = path.to_string_lossy().into_owned();
    run_timed(path, Some(role.to_string()), sql, limits)
}

/// [`run_query`] on a thread of its own, waited for at most `limits.time`.
fn run_timed(
    path: String,
    reader: Option<String>,
    sql: &str,
    limits: QueryLimits,
) -> Result<QueryRows, StoreError> {
    let (send, receive) = std::sync::mpsc::channel();
    let sql = sql.to_string();
    std::thread::spawn(move || {
        let _ = send.send(run_query(&path, reader, &sql, limits));
    });
    match receive.recv_timeout(limits.time) {
        Ok(result) => result,
        Err(_) => Err(StoreError::Lookup(stopped(limits.time))),
    }
}

fn stopped(time: Duration) -> String {
    format!("stopped: the query ran past {} seconds", time.as_secs_f64())
}

/// Whether `sql` begins with SELECT or WITH after leading SQL comments.
/// This is only a prefix check; callers must enforce read-only execution separately.
pub fn starts_a_select(sql: &str) -> bool {
    let mut rest = sql.trim_start();
    loop {
        if let Some(after) = rest.strip_prefix("--") {
            rest = after
                .split_once('\n')
                .map_or("", |(_, tail)| tail)
                .trim_start();
        } else if let Some(after) = rest.strip_prefix("/*") {
            rest = after
                .split_once("*/")
                .map_or("", |(_, tail)| tail)
                .trim_start();
        } else {
            break;
        }
    }
    let word: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphabetic())
        .collect();
    word.eq_ignore_ascii_case("select") || word.eq_ignore_ascii_case("with")
}

/// [`Store::query_schema`] as `reader` sees it, read on `conn`.
fn schema_on(conn: &Connection, reader: Option<&str>) -> Result<Vec<QueryTable>, StoreError> {
    let mut tables = Vec::new();
    for table in QUERY_TABLES {
        if *table == "github_call_log" {
            tables.push(QueryTable {
                name: table.to_string(),
                columns: [
                    "at",
                    "app",
                    "method",
                    "route",
                    "status",
                    "remaining",
                    "ticket",
                    "rate_limit",
                    "rate_reset",
                    "rate_resource",
                    "installation_token",
                    "caller",
                ]
                .iter()
                .map(|s| s.to_string())
                .collect(),
            });
            continue;
        }
        let mut statement = conn.prepare("SELECT name FROM pragma_table_info(?1) ORDER BY cid")?;
        let columns: Vec<String> = statement
            .query_map([table], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        if columns.is_empty() {
            continue;
        }
        let name = match (GUARDED.iter().find(|(guarded, _)| guarded == table), reader) {
            (Some((_, view)), Some(_)) => view,
            _ => table,
        };
        let mut columns = columns;
        for (_, alias, source) in QUERY_ALIASES.iter().filter(|(table, _, _)| *table == *name) {
            // The stored columns an alias reads: its source's names, or the
            // `key` of a CASE over it.
            let described: Vec<&str> = if source.starts_with("CASE ") {
                vec!["key"]
            } else {
                source
                    .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                    .filter(|word| !word.is_empty())
                    .collect()
            };
            for description in described {
                if let Some(at) = columns
                    .iter()
                    .position(|c| c == description || c.starts_with(&format!("{description} (")))
                {
                    columns[at].push_str(&format!(" ({alias})"));
                }
            }
        }
        tables.push(QueryTable {
            name: name.to_string(),
            columns,
        });
    }
    tables.extend(FIGURE_VIEWS.iter().map(|view| QueryTable {
        name: view.name.to_string(),
        columns: view.columns.iter().map(|c| c.to_string()).collect(),
    }));
    Ok(tables)
}

/// Run `sql` on a read-only connection of its own under the authorizer.
fn run_query(
    path: &str,
    reader: Option<String>,
    sql: &str,
    limits: QueryLimits,
) -> Result<QueryRows, StoreError> {
    run_query_try(path, reader, sql, limits, Instant::now(), None)
}

fn run_query_try(
    path: &str,
    reader: Option<String>,
    sql: &str,
    limits: QueryLimits,
    started: Instant,
    first_error: Option<StoreError>,
) -> Result<QueryRows, StoreError> {
    let QueryLimits { time, rows: most } = limits;
    let aliases = first_error.is_some();
    {
        let expired = move || started.elapsed() > time;
        let mut conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.busy_timeout(time)?;
        // The caller's `--schema`, for the names an error gives: read here,
        // so its wait is inside the deadline, and before the views below.
        let tables = schema_on(&conn, reader.as_deref())?;
        // The view is defined before the authorizer is set, in the
        // connection's own temporary schema; the store's file is not
        // written. A role's view holds its own lines, the owner's every line.
        // The session log's views leave out, for a role, each run in the
        // owner's standing topic with another role (harness.md section 3).
        let hidden: Hidden = [
            hidden_view(JOURNAL_VIEW)?,
            hidden_view(SESSION_RUNS_VIEW)?,
            hidden_view(SESSION_EVENTS_VIEW)?,
            hidden_view(DECISIONS_VIEW)?,
            hidden_view("github_call_log")?,
            hidden_view(figures::QUOTA)?,
        ];
        let [journal, runs, events, decisions, github_calls, quota] = &hidden;
        let (rows, readable) = match &reader {
            Some(role) => (
                format!("WHERE role = {}", quoted(role)),
                format!(
                    "WHERE NOT EXISTS (SELECT 1 FROM main.activations a
                         JOIN main.sessions s ON s.id = a.session_id
                         WHERE a.key = r.job AND s.kind = 'dm' AND s.role != {})",
                    quoted(role)
                ),
            ),
            None => (String::new(), String::new()),
        };
        // The owner and admin read the table itself.
        if let Some(role) = &reader {
            let columns = decision_columns(&conn, role)?;
            conn.execute_batch(&format!(
                "CREATE TEMP VIEW {decisions} AS SELECT {columns} FROM main.decisions;
                 CREATE TEMP VIEW {DECISIONS_VIEW} AS SELECT * FROM {decisions};"
            ))?;
        }
        conn.execute_batch(&format!("CREATE TEMP VIEW {github_calls} AS SELECT at, app, method, route, status, remaining, ticket, rate_limit, rate_reset, rate_resource, installation_token, caller FROM main.github_calls WHERE method != 'gh-token'; CREATE TEMP VIEW github_call_log AS SELECT * FROM {github_calls};"))?;
        conn.execute_batch(&format!(
            "CREATE TEMP VIEW {journal} AS SELECT * FROM main.journal {rows};
             CREATE TEMP VIEW {JOURNAL_VIEW} AS SELECT * FROM {journal};
             CREATE TEMP VIEW {runs} AS SELECT r.* FROM main.session_runs r {readable};
             CREATE TEMP VIEW {SESSION_RUNS_VIEW} AS SELECT * FROM {runs};
             CREATE TEMP VIEW {events} AS SELECT e.* FROM main.session_events e
                 WHERE e.run IN (SELECT id FROM {runs});
             CREATE TEMP VIEW {SESSION_EVENTS_VIEW} AS SELECT * FROM {events};
             "
        ))?;
        for view in &FIGURE_VIEWS {
            let sql = match view.name {
                figures::QUOTA => {
                    conn.execute_batch(&format!("CREATE TEMP VIEW {quota} AS {}", view.sql))?;
                    format!("SELECT * FROM {quota}")
                }
                _ => view.sql.to_string(),
            };
            conn.execute_batch(&format!("CREATE TEMP VIEW {} AS {sql}", view.name))?;
        }
        if aliases {
            for table in [
                "posts",
                "events",
                "jobs",
                "tickets",
                "activations",
                "decisions",
                "findings",
                "reviews",
                "journal_own",
            ] {
                let source = match table {
                    "decisions" if reader.is_some() => decisions.to_string(),
                    "journal_own" => journal.to_string(),
                    _ => format!("main.{table}"),
                };
                if table == "journal_own" || (table == "decisions" && reader.is_some()) {
                    conn.execute_batch(&format!("DROP VIEW temp.{table}"))?;
                }
                let extra = QUERY_ALIASES
                    .iter()
                    .filter(|(name, _, _)| *name == table)
                    .map(|(_, alias, expression)| format!(", {expression} AS \"{alias}\""))
                    .collect::<String>();
                conn.execute_batch(&format!(
                    "CREATE TEMP VIEW {table} AS SELECT *{extra} FROM {source}"
                ))?;
            }
        }
        conn.execute_batch("PRAGMA query_only = 1;")?;
        let stored: HashSet<String> = conn
            .prepare(
                "SELECT lower(name) FROM main.sqlite_schema
                 UNION SELECT lower(name) FROM temp.sqlite_schema",
            )?
            .query_map([], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        let why: Arc<Mutex<Option<String>>> = Arc::default();
        {
            let why = why.clone();
            let reader = reader.clone();
            conn.authorizer(Some(move |context: AuthContext<'_>| {
                if let AuthAction::Read {
                    table_name,
                    column_name,
                } = context.action
                    && BLANKED_COLUMNS.iter().any(|(table, column)| {
                        table.eq_ignore_ascii_case(table_name)
                            && column.eq_ignore_ascii_case(column_name)
                    })
                {
                    return Authorization::Ignore;
                }
                match refused(&context, reader.as_deref(), &hidden, &stored) {
                    None => Authorization::Allow,
                    Some(reason) => {
                        let mut why = why.lock().unwrap_or_else(|poison| poison.into_inner());
                        why.get_or_insert(reason);
                        Authorization::Deny
                    }
                }
            }))?;
        }
        conn.progress_handler(1_000, Some(expired))?;
        let refusal = |error: rusqlite::Error| -> StoreError {
            let why = why
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .take();
            match (why, &error) {
                (Some(why), _) if why.ends_with(NOT_LISTED) => {
                    StoreError::Lookup(format!("refused: {why}\n{}", table_list(&tables)))
                }
                (Some(why), _) => StoreError::Lookup(format!("refused: {why}")),
                (None, rusqlite::Error::MultipleStatement) => StoreError::Lookup(
                    "refused: a second statement; yard query runs one SELECT".to_string(),
                ),
                (None, rusqlite::Error::SqliteFailure(failure, _))
                    if failure.code == rusqlite::ErrorCode::OperationInterrupted =>
                {
                    StoreError::Lookup(stopped(time))
                }
                (None, _) => StoreError::Lookup(match real_names(&error, sql, &tables) {
                    Some(names) => format!("the query failed: {error}\n{names}"),
                    None => format!("the query failed: {error}"),
                }),
            }
        };
        let numbered = ticket_ids::numbered(sql, aliases).map_err(StoreError::Lookup)?;
        let mut statement = match conn.prepare(&numbered) {
            Ok(statement) => statement,
            Err(error) => {
                let missing = matches!(&error, rusqlite::Error::SqlInputError { msg, .. } if msg.starts_with("no such column: "))
                    || matches!(&error, rusqlite::Error::SqliteFailure(_, Some(msg)) if msg.starts_with("no such column: "));
                if let Some(first) = first_error {
                    // The alias retry's column error names the column that is
                    // really missing, after its aliases are resolved. Any other
                    // retry error keeps the first error's column.
                    return Err(match missing {
                        true => refusal(error),
                        false => first,
                    });
                }
                let first = refusal(error);
                if missing
                    && matches!(&first, StoreError::Lookup(msg) if msg.starts_with("the query failed: no such column:"))
                {
                    return run_query_try(path, reader.clone(), sql, limits, started, Some(first));
                }
                return Err(first);
            }
        };
        if statement.is_explain() != 0 || !statement.readonly() || !starts_a_select(sql) {
            return Err(StoreError::Lookup(
                "refused: yard query runs one SELECT and nothing else".to_string(),
            ));
        }
        // A column with no name of its own is named as the caller wrote it.
        let written = match numbered == sql {
            true => None,
            false => Some(conn.prepare(sql).map_err(refusal)?),
        };
        let columns: Vec<String> = written
            .as_ref()
            .unwrap_or(&statement)
            .column_names()
            .map(str::to_string)
            .collect();
        drop(written);
        let width = columns.len();
        let mut out = Vec::new();
        let mut more = false;
        let mut inexact = Vec::new();
        let mut rows = statement.query([]).map_err(refusal)?;
        while let Some(row) = rows.next().map_err(refusal)? {
            if out.len() == most {
                more = true;
                break;
            }
            let values = (0..width)
                .map(|at| {
                    let value = row.get_ref(at)?;
                    if matches!(value, ValueRef::Blob(_))
                        || matches!(value, ValueRef::Real(x) if !x.is_finite())
                    {
                        inexact.push((out.len(), at));
                    }
                    Ok::<_, rusqlite::Error>(json_value(value))
                })
                .collect::<Result<Vec<_>, _>>()?;
            out.push(values);
        }
        drop(rows);
        drop(statement);
        Ok(QueryRows {
            columns,
            rows: out,
            more,
            inexact,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;

    use super::*;
    use crate::store::journal_tests::{running, writing};
    use crate::store::testing::{store, ticket};
    use crate::store::{NewPost, PostKind};
    use crate::values::clock::fake::FakeClock;

    /// Removes a store's files when dropped.
    struct Files(PathBuf);

    impl Drop for Files {
        fn drop(&mut self) {
            for suffix in ["", "-wal", "-shm"] {
                let _ = std::fs::remove_file(format!("{}{suffix}", self.0.display()));
            }
        }
    }

    /// A store in a file of its own, which a query's read-only connection
    /// can open; its files are removed when the guard drops.
    fn on_disk(name: &str) -> (Store, Files) {
        let path = crate::store::testing::temp_path(&format!("search-{name}.db"));
        let files = Files(path.clone());
        drop(Files(path.clone()));
        let store = Store::open(&path, Arc::new(FakeClock::new(Timestamp(1_000)))).unwrap();
        (store, files)
    }

    /// One journal line each for flywheel and surveyor, written through
    /// their activations; the store is left as `caller`'s.
    fn two_journals(store: Store, caller: &str) -> Store {
        let a = running(&store, "flywheel", "due:1", None);
        let b = running(&store, "surveyor", "due:2", None);
        let store = writing(store, a, "flywheel");
        store
            .add_journal("flywheel held the rollout", None)
            .unwrap();
        let store = writing(store, b, "surveyor");
        store.add_journal("surveyor secret plan", None).unwrap();
        store.with_caller(caller)
    }

    fn refusal(store: &Store, sql: &str) -> String {
        match store.query(sql) {
            Err(StoreError::Lookup(why)) => why,
            other => panic!("{sql}: expected a refusal, got {other:?}"),
        }
    }

    /// A ticket with two decisions on it: one plain, one recorder-only.
    /// Returns the ticket's id.
    fn ticket_with_two_decisions(store: &Store) -> crate::values::ids::TicketId {
        let t = ticket(store, "a", &[]);
        let plain = crate::store::OwnerSaid {
            ticket: Some(t.id),
            topic: None,
            text: "Yes, plainly.",
            recorded_by: "owner",
            said_at: store.now(),
        };
        store
            .record_owner_said_with(&plain, &crate::store::Terms::default())
            .unwrap();
        let withheld = crate::store::OwnerSaid {
            ticket: Some(t.id),
            topic: None,
            text: "Yes, zebra.",
            recorded_by: "surveyor",
            said_at: store.now(),
        };
        let terms = crate::store::Terms {
            asked: Some("May I zebra?"),
            covers: Some("the zebra"),
            keep_list: Some(crate::store::KeepItem::Credentials),
            ..Default::default()
        };
        store.record_owner_said_with(&withheld, &terms).unwrap();
        t.id
    }

    #[test]
    fn a_role_can_count_decisions_without_reading_a_column() {
        let (store, _files) = on_disk("count-decisions");
        ticket_with_two_decisions(&store);
        let store = store.with_caller("flywheel");
        assert_eq!(
            store.query("SELECT count(*) FROM decisions").unwrap().rows,
            [[serde_json::json!(2)]]
        );
    }

    #[test]
    fn a_role_can_join_decisions_without_reading_a_column() {
        let (store, _files) = on_disk("join-decisions");
        let ticket = ticket_with_two_decisions(&store);
        let store = store.with_caller("flywheel");
        let rows = store
            .query("select t.id from tickets t left join decisions d on 1=1 limit 1")
            .unwrap()
            .rows;
        assert_eq!(rows, [[serde_json::json!(ticket.0)]]);
    }

    #[test]
    fn query_reports_unknown_column_after_resolving_alias() {
        let (store, _files) = on_disk("alias-unknown-column");
        let why = refusal(&store, "select id,status,step from tickets where id=3319");
        assert!(why.contains("no such column: step"), "{why}");
    }

    #[test]
    fn query_aliases_preserve_existing_reads_and_refusals() {
        let (store, _files) = on_disk("aliases");
        let t = ticket(&store, "a", &[]);
        store
            .new_post(&NewPost {
                sender: "surveyor".into(),
                addressee: Some("flywheel".into()),
                kind: PostKind::Post,
                ticket: Some(t.id),
                reply_to: None,
                body: "hello".into(),
            })
            .unwrap();
        let store = two_journals(store, "flywheel");
        let mut store = store;
        for caller in ["flywheel", "owner"] {
            store = store.with_caller(caller);
            for (table, alias, source) in QUERY_ALIASES {
                let schema = store.query_schema().unwrap();
                if let Some(table_schema) = schema.iter().find(|t| t.name == *table) {
                    let line = table_schema.line();
                    assert!(line.contains(&format!("({alias})")), "{line}");
                } else {
                    assert_eq!((caller, *table), ("owner", "journal_own"));
                }
                let sql = format!("SELECT {alias} FROM {table} LIMIT 1");
                let rows = store.query(&sql).unwrap_or_else(|e| panic!("{sql}: {e:?}"));
                if !source.starts_with("CASE ") {
                    let real = store
                        .query(&format!("SELECT {source} FROM {table} LIMIT 1"))
                        .unwrap();
                    assert_eq!(rows.rows, real.rows, "{sql}");
                }
            }
            for (table, names) in [
                ("tickets", "step pr host reason closed_at"),
                ("jobs", "step outcome at created_at"),
                ("activations", "at kind reason"),
                ("commitments", "at kind"),
                ("posts", "state resolved_at"),
                ("decisions", "state"),
                ("lessons", "scope"),
                ("findings", "ticket"),
            ] {
                for name in names.split_whitespace() {
                    let sql = format!("SELECT {name} FROM {table}");
                    let why = refusal(&store, &sql);
                    assert!(
                        why.contains("no such column:") && why.contains(&format!("{table}:")),
                        "{sql}: {why}"
                    );
                }
            }
            assert!(
                store
                    .query("SELECT id FROM tickets JOIN events ON tickets.id = events.ticket_id")
                    .is_ok()
            );
            let star = store.query("SELECT * FROM posts").unwrap();
            assert!(!star.columns.iter().any(|c| c == "text"));
            assert!(
                store
                    .query("SELECT text FROM posts WHERE body LIKE 't-1815-%'")
                    .is_ok()
            );
            assert!(refusal(&store, "SELECT text FROM posts, tokens").contains("no such column"));
        }
    }

    #[test]
    fn the_new_aliases_read_their_stored_columns() {
        let (store, _files) = on_disk("new-aliases");
        let t = ticket(&store, "a", &[]);
        let n = t.id.0;
        store
            .conn
            .execute_batch(&format!(
                "INSERT INTO sessions (role, kind, key, created_at)
                     VALUES ('surveyor', 'dm', 'dm:surveyor', 0);
                 INSERT INTO activations (role, subject_kind, subject_id, state, key, queued_at, session_id)
                     VALUES ('surveyor', 'improve', NULL, 'queued', 'improve-alias', 0, last_insert_rowid()),
                            ('surveyor', 'due', 'S-1', 'queued', 'due-alias', 0, last_insert_rowid());
                 INSERT INTO events (ticket_id, at, name, payload)
                     VALUES ({n}, 0, 'probe', '{{\"n\":1}}');"
            ))
            .unwrap();
        let rows = |sql: &str| {
            store
                .query(sql)
                .unwrap_or_else(|e| panic!("{sql}: {e:?}"))
                .rows
        };
        assert_eq!(
            rows("SELECT subject FROM activations WHERE subject='improve'").len(),
            1
        );
        assert_eq!(
            rows("SELECT subject FROM activations WHERE subject='due:S-1'").len(),
            1
        );
        assert_eq!(
            rows("SELECT subject FROM activations WHERE subject='due'").len(),
            0
        );
        assert_eq!(
            rows("SELECT body ->> 'n' FROM events"),
            [[serde_json::json!(1)]]
        );
        assert_eq!(
            rows(&format!("SELECT id FROM tickets WHERE number = {n}")),
            [[serde_json::json!(n)]]
        );
        assert_eq!(
            rows(&format!("SELECT id FROM tickets WHERE number = 't-{n}'")),
            [[serde_json::json!(n)]]
        );
        // A result column named `number` is the query's own, as before.
        assert_eq!(
            rows(&format!(
                "SELECT 't-{n}' AS number FROM tickets WHERE number = 't-{n}'"
            )),
            [[serde_json::json!(format!("t-{n}"))]]
        );
    }

    #[test]
    fn a_decision_reads_its_time_as_created_at() {
        let (store, _files) = on_disk("decision-created-at");
        ticket_with_two_decisions(&store);
        let mut store = store;
        for caller in ["flywheel", "owner"] {
            store = store.with_caller(caller);
            let by_at = store
                .query("SELECT at FROM decisions WHERE at >= 0 ORDER BY at")
                .unwrap();
            let by_created = store
                .query("SELECT created_at FROM decisions WHERE created_at >= 0 ORDER BY created_at")
                .unwrap();
            // The role sees its own plain decision and not the owner's
            // recorder-only one, whose time is withheld (`at` is NULL there).
            let shown = match caller {
                "owner" => 2,
                _ => 1,
            };
            assert_eq!(by_created.rows.len(), shown, "{caller}");
            assert_eq!(by_created.rows, by_at.rows, "{caller}");
        }
    }

    #[test]
    fn a_printed_ticket_id_compares_as_its_number_with_ticket_columns_only() {
        let (store, _files) = on_disk("printed-ticket-ids");
        let t = ticket_with_two_decisions(&store);
        let n = t.0;
        store
            .new_post(&NewPost {
                sender: "surveyor".into(),
                addressee: Some("flywheel".into()),
                kind: PostKind::Post,
                ticket: Some(t),
                reply_to: None,
                body: format!("t-{n}"),
            })
            .unwrap();
        store
            .conn
            .execute_batch(&format!(
                "INSERT INTO events (ticket_id, at, name, payload)
                     VALUES ({n}, 0, 'probe', '{{\"ticket\":\"t-{n}\",\"n\":{n}}}');
                 INSERT INTO jobs (kind, key, started_at, caller)
                     VALUES ('build', 't-{n}', 0, 'flywheel'), ('build', 't-{n}-1', 0, 'flywheel');"
            ))
            .unwrap();
        let mut store = store;
        for caller in ["flywheel", "owner"] {
            store = store.with_caller(caller);
            let count = |sql: &str| {
                let sql = sql.replace('#', &n.to_string());
                let rows = store.query(&sql).unwrap_or_else(|e| panic!("{sql}: {e:?}"));
                rows.rows[0][0].as_i64().unwrap()
            };
            for (table, column) in [
                ("events", "ticket_id"),
                ("tickets", "id"),
                ("decisions", "ticket_id"),
                ("posts", "ticket"),
                // Names that exist only as query aliases.
                ("events", "ticket"),
                ("posts", "ticket_id"),
                ("jobs", "ticket_id"),
            ] {
                let all = count(&format!("SELECT count(*) FROM {table} WHERE {column} = #"));
                assert!(all > 0, "{table}.{column}");
                for test in [
                    format!("{column} = 't-#'"),
                    format!("{column}=='t-#'"),
                    format!("'t-#' = x.{column}"),
                    format!("x.{column} IN ('t-0', 't-#')"),
                    format!("NOT {column} != 't-#'"),
                    format!("NOT {column} <> 't-#'"),
                    format!("NOT {column} NOT IN ('t-#')"),
                    format!("({column}) = 't-#'"),
                    format!("((x.{column})) = ('t-#')"),
                    format!("('t-#') = ({column})"),
                    format!("({column}) IN (('t-#'))"),
                ] {
                    let sql = format!("SELECT count(*) FROM {table} AS x WHERE {test}");
                    assert_eq!(count(&sql), all, "{sql}");
                }
            }
            for sql in [
                "WITH c AS (SELECT id FROM tickets) SELECT count(*) FROM c WHERE c.id = 't-#'",
                "WITH c AS (SELECT id AS wanted FROM tickets)
                     SELECT count(*) FROM c WHERE wanted = 't-#'",
                "WITH c(wanted) AS (SELECT id FROM tickets)
                     SELECT count(*) FROM c WHERE wanted = 't-#'",
                "SELECT count(*) FROM (SELECT * FROM (SELECT t.id one FROM tickets t))
                     WHERE one = 't-#'",
                "SELECT count(*) FROM (SELECT id AS wanted FROM tickets WHERE wanted = 't-#')",
                "SELECT count(*) FROM ((SELECT id FROM tickets)) WHERE id = 't-#'",
                "SELECT count(*) FROM (tickets) WHERE id = 't-#'",
                "SELECT count(*) FROM jobs JOIN ((SELECT id FROM tickets)) AS chosen ON chosen.id = 't-#' WHERE key = 't-#'",
                "SELECT count(*) FROM (SELECT key AS ticket, count(*) FROM jobs GROUP BY key HAVING ticket = 't-#')",
                // The missing ticket_id triggers the alias-view retry. On that
                // view SQLite resolves ticket to the new column, not key.
                "SELECT count(*) FROM (SELECT key AS ticket, ticket_id FROM jobs WHERE ticket = 't-#')",
                "SELECT count(*) FROM (SELECT ticket_id FROM events WHERE name = 'probe')
                     WHERE ticket_id = 't-#'",
                // Text is compared as written.
                "SELECT count(*) FROM jobs WHERE key = 't-#'",
                "SELECT count(*) FROM posts WHERE body = 't-#'",
                "SELECT count(*) FROM events WHERE payload ->> 'ticket' = 't-#'",
                "SELECT count(*) FROM (SELECT key AS ticket FROM jobs) WHERE ticket = 't-#'",
            ] {
                assert_eq!(count(sql), 1, "{sql}");
            }
            // A value that is no ticket id stays text, whatever it is named.
            for sql in [
                "SELECT count(*) FROM (SELECT json_extract(payload, '$.n') AS ticket FROM events)
                     WHERE ticket = 't-#'",
                "WITH c AS (SELECT payload ->> 'n' AS ticket_id FROM events)
                     SELECT count(*) FROM c WHERE (ticket_id) IN ('t-#')",
                "SELECT count(*) FROM tickets WHERE abs(id) = 't-#'",
            ] {
                assert_eq!(count(sql), 0, "{sql}");
            }
            let mixed = format!(
                "SELECT * FROM (SELECT id AS v FROM tickets UNION SELECT key FROM jobs)
                     WHERE v = 't-{n}'"
            );
            assert!(refusal(&store, &mixed).contains(&format!("write {n} ")));
            let shown = store.query("SELECT id = 't-1' FROM tickets").unwrap();
            assert_eq!(shown.columns, ["id = 't-1'"]);
        }
    }

    #[test]
    fn alias_retry_preserves_runtime_errors() {
        let (store, _files) = on_disk("alias-retry-errors");
        store
            .new_post(&NewPost {
                sender: "surveyor".into(),
                addressee: Some("flywheel".into()),
                kind: PostKind::Post,
                ticket: None,
                reply_to: None,
                body: "hello".into(),
            })
            .unwrap();
        store
            .conn
            .execute(
                "INSERT INTO jobs (kind, key, started_at, caller) VALUES ('build', 'other-key', 0, 'flywheel')",
                [],
            )
            .unwrap();
        let store = store.with_caller("flywheel");
        let recursive = store.query("WITH RECURSIVE journal_own(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM journal_own WHERE n < 3) SELECT count(*) FROM journal_own").unwrap();
        assert_eq!(recursive.rows, [[serde_json::json!(3)]]);
        let error = refusal(&store, "SELECT json_extract(text, '$') FROM posts");
        assert!(
            error.contains("malformed JSON") && !error.contains("no such column"),
            "{error}"
        );
        let rows = store
            .query("SELECT ticket, ticket_id FROM jobs WHERE key = 'other-key'")
            .unwrap();
        assert_eq!(
            rows.rows,
            [[serde_json::Value::Null, serde_json::Value::Null]]
        );
    }

    #[test]
    fn a_search_finds_a_journal_line_by_a_word_in_its_text() {
        let (store, _) = store();
        let a = running(&store, "flywheel", "due:1", None);
        let store = writing(store, a, "flywheel");
        let line = store
            .add_journal("rejected the retry: the flake is in the harness", None)
            .unwrap();
        let store = store.with_caller("flywheel");
        let hits = store.search("flake", &SearchFilter::default()).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(
            (hits[0].kind.as_str(), hits[0].name.as_str()),
            ("journal", line.name().as_str())
        );
        assert!(hits[0].snippet.contains("[flake]"), "{}", hits[0].snippet);
        assert!(
            store
                .search("absent", &SearchFilter::default())
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn a_role_searches_only_its_own_journal_and_every_other_kind() {
        let (store, _) = store();
        let t = ticket(&store, "a", &[]);
        let store = two_journals(store, "flywheel");
        store
            .new_post(&NewPost {
                sender: "surveyor".to_string(),
                addressee: Some("flywheel".to_string()),
                kind: PostKind::Post,
                ticket: Some(t.id),
                reply_to: None,
                body: "the plan for the rollout".to_string(),
            })
            .unwrap();
        let names = |store: &Store, words: &str, filter: SearchFilter| -> Vec<String> {
            store
                .search(words, &filter)
                .unwrap()
                .into_iter()
                .map(|hit| hit.name)
                .collect()
        };
        assert_eq!(names(&store, "plan", SearchFilter::default()).len(), 1);
        assert!(names(&store, "secret", SearchFilter::default()).is_empty());
        assert_eq!(names(&store, "rollout", SearchFilter::default()).len(), 2);
        assert_eq!(
            names(
                &store,
                "rollout",
                SearchFilter {
                    kind: Some("journal".to_string()),
                    ..SearchFilter::default()
                }
            ),
            vec!["J-1"]
        );
        assert_eq!(
            names(
                &store,
                "rollout",
                SearchFilter {
                    ticket: Some(t.id),
                    ..SearchFilter::default()
                }
            )
            .len(),
            1
        );
        assert_eq!(
            names(
                &store,
                "rollout",
                SearchFilter {
                    role: Some("surveyor".to_string()),
                    ..SearchFilter::default()
                }
            )
            .len(),
            1
        );
        let owner = store.with_caller("owner");
        assert_eq!(
            names(&owner, "secret", SearchFilter::default()),
            vec!["J-2"]
        );
        let lane = owner.with_caller("lane:4");
        assert!(matches!(
            lane.search("plan", &SearchFilter::default()),
            Err(StoreError::Lookup(_))
        ));
    }

    /// A recorder-only record's words are found by its recorder and the
    /// owner, and by no other role (D-1452-1).
    #[test]
    fn a_recorder_only_record_is_found_by_its_recorder_and_the_owner() {
        let (store, _) = store();
        let t = ticket(&store, "a", &[]);
        let said = crate::store::OwnerSaid {
            ticket: Some(t.id),
            topic: None,
            text: "Yes, rotate the zebra key.",
            recorded_by: "surveyor",
            said_at: store.now(),
        };
        let terms = crate::store::Terms {
            keep_list: Some(crate::store::KeepItem::Credentials),
            ..Default::default()
        };
        store.record_owner_said_with(&said, &terms).unwrap();
        let mut store = store;
        for (caller, hits) in [("surveyor", 1), ("flywheel", 0), ("owner", 1)] {
            store = store.with_caller(caller);
            let found = store.search("zebra", &SearchFilter::default()).unwrap();
            assert_eq!(found.len(), hits, "{caller}");
        }
    }

    #[test]
    fn a_query_waits_on_the_store_connection_for_nothing_outside_its_deadline() {
        let (mut store, _files) = on_disk("schema-deadline");
        let stall = Duration::from_secs(2);
        // A store connection that is slow to answer, as one waiting on a
        // lock is: whatever `query_within` reads on it is outside `time`.
        store
            .conn
            .authorizer(Some(move |_: AuthContext<'_>| {
                std::thread::sleep(stall);
                Authorization::Allow
            }))
            .unwrap();
        let started = Instant::now();
        let result = store.query_within(
            "SELECT 1",
            QueryLimits {
                time: Duration::from_secs(1),
                rows: QUERY_ROWS,
            },
        );
        assert!(started.elapsed() < stall, "{:?}", started.elapsed());
        assert_eq!(result.unwrap().rows.len(), 1);
    }

    #[test]
    fn an_unknown_column_error_lists_the_tables_columns() {
        let (store, _files) = on_disk("unknown-column");
        let why = refusal(&store, "SELECT nonsense FROM posts");
        assert!(
            why.lines()
                .any(|line| line.starts_with("posts: ") && line.contains("body")),
            "{why}"
        );
    }

    /// The lines of `why` after the first, which is the error itself.
    fn names_after(why: &str) -> Vec<&str> {
        why.lines().skip(1).collect()
    }

    #[test]
    fn an_unknown_column_in_a_join_lists_each_named_tables_columns() {
        let (store, _files) = on_disk("unknown-join");
        let store = store.with_caller("flywheel");
        let schema = store.query_schema().unwrap();
        let line = |name: &str| schema.iter().find(|t| t.name == name).unwrap().line();
        let sql = "SELECT p.nope, t.id FROM Posts p JOIN tickets t ON t.id = p.ticket_id";
        let why = refusal(&store, sql);
        assert!(
            why.starts_with("the query failed: no such column: p.nope"),
            "{why}"
        );
        assert_eq!(names_after(&why), [line("posts"), line("tickets")]);
        // A role's view is named whole; `journal` is not a word of the query.
        let why = refusal(&store, "SELECT nope FROM journal_own");
        assert_eq!(names_after(&why), [line("journal_own")]);
        // No listed table is named: the list of tables, never an identity
        // table's columns.
        for sql in ["SELECT nope", "SELECT nope FROM tokens"] {
            let why = refusal(&store, sql);
            assert_eq!(names_after(&why), [table_list(&schema)], "{sql}");
        }
    }

    #[test]
    fn an_unknown_or_unlisted_table_lists_the_callers_tables() {
        let (store, _files) = on_disk("unknown-table");
        let mut store = store;
        for (caller, has, lacks) in [
            ("flywheel", "journal_own", "journal"),
            ("owner", "journal", "journal_own"),
        ] {
            store = store.with_caller(caller);
            for (sql, first) in [
                (
                    "SELECT * FROM nope",
                    "the query failed: no such table: nope",
                ),
                (
                    "SELECT * FROM sqlite_master",
                    "refused: sqlite_master is not a table yard query reads; \
                     `yard query --schema` lists them",
                ),
            ] {
                let why = refusal(&store, sql);
                assert!(why.starts_with(first), "{sql}: {why}");
                let after = names_after(&why);
                assert_eq!(after.len(), 1, "{sql}: {why}");
                let names: Vec<&str> = after[0]
                    .strip_prefix("tables: ")
                    .unwrap()
                    .split(", ")
                    .collect();
                assert!(names.contains(&"posts") && names.contains(&has), "{why}");
                assert!(!names.contains(&lacks), "{caller}: {why}");
                assert!(
                    !names.iter().any(|name| IDENTITY_TABLES.contains(name)),
                    "{why}"
                );
            }
        }
    }

    #[test]
    fn other_refusals_and_errors_add_no_names() {
        let (store, _files) = on_disk("no-names");
        let store = store.with_caller("flywheel");
        assert_eq!(
            refusal(&store, "SELECT * FROM tokens"),
            "refused: tokens is an identity table: yard query never reads it"
        );
        for sql in [
            "SELECT * FROM journal",
            "DELETE FROM posts",
            "SELECT 1 FROM posts; SELECT 2",
            "SELECT id FROM posts WHERE",
        ] {
            let why = refusal(&store, sql);
            assert_eq!(names_after(&why), [""; 0], "{sql}");
        }
    }

    #[test]
    fn a_query_reads_a_listed_table_and_caps_its_rows() {
        let (store, _files) = on_disk("rows");
        let store = two_journals(store, "flywheel");
        let rows = store.query("SELECT role, text FROM journal_own").unwrap();
        assert_eq!(rows.columns, vec!["role", "text"]);
        assert_eq!(
            rows.rows,
            vec![vec![
                serde_json::json!("flywheel"),
                serde_json::json!("flywheel held the rollout")
            ]]
        );
        let many = store
            .query(
                "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 600)
                 SELECT i FROM n",
            )
            .unwrap();
        assert_eq!((many.rows.len(), many.more), (QUERY_ROWS, true));
        let schema = store.query_schema().unwrap();
        let names: Vec<&str> = schema.iter().map(|table| table.name.as_str()).collect();
        assert!(names.contains(&"posts") && names.contains(&JOURNAL_VIEW));
        assert!(!names.contains(&"journal") && !names.contains(&"tokens"));
    }

    #[test]
    fn a_write_a_pragma_an_attach_a_second_statement_and_tokens_are_refused() {
        let (store, _files) = on_disk("refused");
        let store = two_journals(store, "flywheel");
        for (sql, why) in [
            (
                "INSERT INTO posts (at, sender, addressee, kind, body) VALUES (0, 'x', 'y', 'post', 'z')",
                "INSERT is refused",
            ),
            ("DELETE FROM posts", "DELETE is refused"),
            ("PRAGMA table_info(tokens)", "PRAGMA table_info is refused"),
            (
                "ATTACH DATABASE '/tmp/other.db' AS other",
                "ATTACH is refused",
            ),
            ("SELECT * FROM tokens", "tokens is an identity table"),
            ("SELECT count(*) FROM tokens", "tokens is an identity table"),
            ("SELECT * FROM console_sessions", "identity table"),
            (
                "SELECT * FROM sqlite_master",
                "not a table yard query reads",
            ),
            ("SELECT * FROM search_text", "not a table yard query reads"),
            ("SELECT * FROM pragma_table_info('tokens')", "refused"),
            ("SELECT * FROM pragma_database_list", "refused"),
            ("SELECT * FROM sqlite_temp_schema", "refused"),
            (
                "WITH x AS (SELECT * FROM tokens) SELECT * FROM x",
                "identity table",
            ),
            ("SELECT 1; SELECT 2", "a second statement"),
            ("CREATE TEMP TABLE x (y)", "refused"),
            ("BEGIN", "refused"),
        ] {
            let refused = refusal(&store, sql);
            assert!(refused.contains(why), "{sql}: {refused}");
        }
        let owner = store.with_caller("owner");
        assert!(refusal(&owner, "SELECT * FROM tokens").contains("identity table"));
        assert!(
            refusal(
                &owner,
                "INSERT INTO lookups (role, kind, rows, at) VALUES ('x', 'query', 0, 0)"
            )
            .contains("INSERT is refused")
        );
    }

    /// D-1452-1: a query gives another role none of the words of a
    /// recorder-only record, whatever its shape.
    #[test]
    fn a_query_reads_no_words_of_another_roles_recorder_only_record() {
        let (store, _files) = on_disk("recorder-only");
        let t = ticket(&store, "a", &[]);
        let said = crate::store::OwnerSaid {
            ticket: Some(t.id),
            topic: None,
            text: "Yes, zebra.",
            recorded_by: "surveyor",
            said_at: store.now(),
        };
        let terms = crate::store::Terms {
            asked: Some("May I zebra?"),
            covers: Some("the zebra"),
            keep_list: Some(crate::store::KeepItem::Credentials),
            ..Default::default()
        };
        store.record_owner_said_with(&said, &terms).unwrap();
        store
            .record_decision(
                t.id,
                crate::store::DecisionKind::Role,
                "plain words",
                None,
                None,
                None,
            )
            .unwrap();
        let shapes = [
            "SELECT * FROM decisions",
            "SELECT text, asked, covers FROM decisions WHERE recorder_only = 1",
            "SELECT d.text, d.asked FROM tickets t JOIN decisions d ON d.ticket_id = t.id",
            "SELECT (SELECT group_concat(text || coalesce(covers, '')) FROM decisions)",
            "SELECT * FROM (SELECT text, covers FROM temp.decisions)",
            "WITH x AS (SELECT * FROM decisions) SELECT text, asked, covers FROM x",
        ];
        let guess = "SELECT count(*) FROM decisions WHERE text LIKE '%zebra%' \
                     OR asked LIKE '%zebra%' OR covers LIKE '%zebra%'";
        let mut store = store;
        for (caller, whole) in [
            ("flywheel", false),
            ("surveyor", true),
            ("owner", true),
            ("admin", true),
        ] {
            store = store.with_caller(caller);
            for sql in shapes {
                if caller != "flywheel" && sql.contains("temp.") {
                    continue;
                }
                let rows = format!("{:?}", store.query(sql).unwrap().rows);
                assert_eq!(rows.contains("zebra"), whole, "{caller}: {sql}: {rows}");
            }
            let found = store.query(guess).unwrap().rows;
            assert_eq!(found, [[serde_json::json!(i64::from(whole))]], "{caller}");
        }
        let store = store.with_caller("flywheel");
        let aliased = store
            .query("SELECT body FROM decisions WHERE ticket IS NOT NULL")
            .unwrap();
        assert!(!format!("{:?}", aliased.rows).contains("zebra"));
        let rows = store
            .query("SELECT id, ticket_id, recorded_by, text, asked, at FROM decisions ORDER BY id")
            .unwrap()
            .rows;
        let note = crate::store::recorder_only_note("surveyor");
        let null = serde_json::Value::Null;
        assert_eq!(
            rows[0],
            [
                serde_json::json!(1),
                serde_json::json!(t.id.0),
                serde_json::json!("surveyor"),
                serde_json::json!(note),
                null.clone(),
                null,
            ]
        );
        assert_eq!(rows[1][3], "plain words");
        for sql in [
            "SELECT text FROM main.decisions",
            "WITH decisions AS (SELECT * FROM main.decisions) SELECT text FROM decisions",
            "SELECT * FROM (SELECT * FROM main.decisions) AS decisions",
        ] {
            let refused = refusal(&store, sql);
            assert!(
                refused.contains("only through the view decisions"),
                "{sql}: {refused}"
            );
        }
        let schema = store.query_schema().unwrap();
        assert!(schema.iter().any(|table| table.name == "decisions"));
    }

    #[test]
    fn a_join_or_subquery_cannot_reach_another_roles_journal_lines() {
        let (store, _files) = on_disk("journal");
        let store = two_journals(store, "flywheel");
        let journal = store
            .query("SELECT ticket_id, text FROM journal_own")
            .unwrap();
        assert_eq!(
            journal.rows,
            [[
                serde_json::Value::Null,
                serde_json::json!("flywheel held the rollout")
            ]]
        );
        for sql in [
            "SELECT * FROM journal",
            "SELECT * FROM journal_own JOIN journal ON journal.id != journal_own.id",
            "SELECT * FROM journal_own WHERE id IN (SELECT id FROM journal)",
            "SELECT (SELECT text FROM journal WHERE role = 'surveyor')",
            "SELECT * FROM (SELECT * FROM journal) AS journal_own",
            "WITH journal_own AS (SELECT * FROM journal) SELECT * FROM journal_own",
            "SELECT * FROM main.journal",
            "SELECT count(*) FROM journal",
        ] {
            let refused = refusal(&store, sql);
            assert!(
                refused.contains("only through the view journal_own"),
                "{sql}: {refused}"
            );
        }
        let texts = |store: &Store, sql: &str| -> Vec<serde_json::Value> {
            store
                .query(sql)
                .unwrap()
                .rows
                .into_iter()
                .map(|mut row| row.remove(0))
                .collect()
        };
        assert_eq!(
            texts(&store, "SELECT text FROM journal_own ORDER BY id"),
            vec![serde_json::json!("flywheel held the rollout")]
        );
        // The owner reads every line, through the view or the table.
        let owner = store.with_caller("owner");
        assert_eq!(texts(&owner, "SELECT text FROM journal").len(), 2);
        assert_eq!(texts(&owner, "SELECT text FROM journal_own").len(), 2);
        let lane = owner.with_caller("lane:3");
        assert!(matches!(lane.query("SELECT 1"), Err(StoreError::Lookup(_))));
    }

    /// H8: a role or the owner lists the session log's two tables through
    /// their views; a role's view leaves out another role's run in the
    /// owner's standing topic, and no join reaches the tables past it.
    #[test]
    fn a_role_queries_the_session_log_through_its_views() {
        let (store, _files) = on_disk("session-log");
        store
            .conn
            .execute_batch(
                "INSERT INTO sessions (role, kind, key, created_at)
                     VALUES ('surveyor', 'dm', 'dm:surveyor', 0);
                 INSERT INTO activations (role, subject_kind, state, key, queued_at, session_id)
                     VALUES ('surveyor', 'post', 'queued', 't-0-activation-5-9', 0,
                             last_insert_rowid());",
            )
            .unwrap();
        let said = |text: &str| [serde_json::json!({"kind": "said", "at": 1_000, "text": text})];
        store
            .log_append("t-0-activation-5-9", 0, &said("private"))
            .unwrap();
        let t = ticket(&store, "t", &[]);
        store
            .log_append(&format!("t-{}-build-1-1", t.id.0), 0, &said("open"))
            .unwrap();
        let texts = |store: &Store, sql: &str| -> Vec<serde_json::Value> {
            store
                .query(sql)
                .unwrap()
                .rows
                .into_iter()
                .map(|mut row| row.remove(0))
                .collect()
        };
        let role = store.with_caller("flywheel");
        assert_eq!(
            texts(&role, "SELECT text FROM session_events_readable"),
            vec![serde_json::json!("open")]
        );
        assert_eq!(
            texts(&role, "SELECT kind FROM session_runs_readable"),
            vec![serde_json::json!("build")]
        );
        for sql in [
            "SELECT * FROM session_runs",
            "SELECT * FROM session_events",
            "SELECT count(*) FROM session_runs",
            "SELECT count(*) FROM session_events",
            "SELECT * FROM session_events_readable e JOIN session_events x ON x.run != e.run",
            "WITH session_runs_readable AS (SELECT * FROM session_runs) \
             SELECT * FROM session_runs_readable",
        ] {
            let refused = refusal(&role, sql);
            assert!(
                refused.contains("only through the view"),
                "{sql}: {refused}"
            );
        }
        let names: Vec<String> = role
            .query_schema()
            .unwrap()
            .into_iter()
            .map(|table| table.name)
            .collect();
        assert!(
            names.contains(&"session_runs_readable".to_string()),
            "{names:?}"
        );
        assert!(!names.contains(&"session_runs".to_string()), "{names:?}");
        // The role whose standing topic it is reads it; the owner reads it
        // through the view or the table.
        let surveyor = role.with_caller("surveyor");
        assert_eq!(
            texts(&surveyor, "SELECT text FROM session_events_readable").len(),
            2
        );
        let owner = surveyor.with_caller("owner");
        assert_eq!(texts(&owner, "SELECT text FROM session_events").len(), 2);
        assert_eq!(
            texts(&owner, "SELECT id FROM session_runs_readable").len(),
            2
        );
    }

    #[test]
    fn values_and_failed_lookups_are_refused_and_counted() {
        let (store, _files) = on_disk("values");
        let store = store.with_caller("flywheel");
        assert!(refusal(&store, "VALUES (1)").contains("one SELECT"));
        assert!(refusal(&store, "/* c */ values (1)").contains("one SELECT"));
        assert!(store.search("   ", &SearchFilter::default()).is_err());
        let owner = store.with_caller("owner");
        let counted: Vec<(String, i64)> = owner
            .conn
            .prepare("SELECT kind, rows FROM lookups ORDER BY id")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(
            counted,
            vec![
                ("query".to_string(), 0),
                ("query".to_string(), 0),
                ("search".to_string(), 0)
            ]
        );
    }

    #[test]
    fn a_query_past_five_seconds_is_stopped() {
        let (store, _files) = on_disk("slow");
        let store = store.with_caller("flywheel");
        // Time spent inside one built-in call, where no progress check
        // runs: the production clock must still stop it at five seconds.
        let started = Instant::now();
        let why = match store.query(
            "SELECT length(trim(printf('%.*c', 500000, 'a'), printf('%.*c', 39999, 'b') || 'a'))",
        ) {
            Err(StoreError::Lookup(why)) => why,
            other => panic!("expected a stop, got {other:?}"),
        };
        assert!(started.elapsed() < Duration::from_secs(8));
        assert!(why.contains("ran past 5 seconds"), "{why}");
    }

    /// t-1094: failed jobs can be counted by their reason through `yard
    /// query`; a job that succeeded has none.
    #[test]
    fn a_query_counts_failed_jobs_by_reason() {
        use crate::values::runner::{JobKind, JobState, Usage};
        let (store, _files) = on_disk("reasons");
        let id = ticket(&store, "work", &[]).id;
        let run = store.start_run(id, "test-host").unwrap();
        for failure in [Some("timeout"), Some("timeout"), Some("exit 1"), None] {
            let job = store.new_job(run, id, JobKind::Review).unwrap().id;
            let usage = Usage {
                failure: failure.map(String::from),
                ..Usage::default()
            };
            let state = match failure {
                Some(_) => JobState::Failed,
                None => JobState::Succeeded,
            };
            store
                .finish_job_using(job, state, "log", None, &usage)
                .unwrap();
        }
        let store = store.with_caller("owner");
        let rows = store
            .query(
                "select reason, count(*) from jobs where state='failed' \
                 group by reason order by reason",
            )
            .unwrap();
        assert_eq!(
            rows.rows,
            [
                vec![serde_json::json!("exit 1"), serde_json::json!(1)],
                vec![serde_json::json!("timeout"), serde_json::json!(2)],
            ]
        );
        // The review worker's nonce is read as NULL.
        store
            .conn
            .execute("UPDATE jobs SET review_nonce = 'secret'", [])
            .unwrap();
        let alias_rows = store
            .query("select ticket, ticket_id, review_nonce from jobs")
            .unwrap();
        for row in alias_rows.rows {
            assert_eq!(
                row,
                [
                    serde_json::json!(id.0),
                    serde_json::json!(id.0),
                    serde_json::Value::Null
                ]
            );
        }
        let rows = store
            .query("select count(*), max(review_nonce) from jobs")
            .unwrap();
        assert_eq!(
            rows.rows,
            [vec![serde_json::json!(4), serde_json::Value::Null]]
        );
    }

    #[test]
    fn role_queries_safe_github_log_not_the_underlying_table() {
        let (store, _files) = on_disk("github-call-log");
        let call = crate::store::GithubCall {
            app: "agents".into(),
            method: "GET".into(),
            route: "/repos/{owner}/{repo}/pulls".into(),
            status: Some(304),
            remaining: Some(42),
            ticket: Some(TicketId(7)),
            actor: None,
            outcome: None,
            rate_limit: None,
            rate_reset: None,
            rate_resource: None,
            installation_token: Some(true),
            caller: Some("conductor".into()),
        };
        store.record_github_call(&call).unwrap();
        let mut handout = call.clone();
        handout.method = "gh-token".into();
        handout.route = "secret-token".into();
        store.record_github_call(&handout).unwrap();
        let role = store.with_caller("flywheel");
        let rows = role
            .query("SELECT route, ticket, status, caller FROM github_call_log")
            .unwrap();
        assert_eq!(
            rows.rows,
            [vec![
                serde_json::json!("/repos/{owner}/{repo}/pulls"),
                serde_json::json!(7),
                serde_json::json!(304),
                serde_json::json!("conductor")
            ]]
        );
        assert!(role.query("SELECT * FROM main.github_calls").is_err());
        assert!(role.query("WITH github_call_log AS (SELECT * FROM main.github_calls) SELECT * FROM github_call_log").is_err());
    }

    #[test]
    fn a_roles_searches_and_queries_are_counted_with_their_rows() {
        let (store, _files) = on_disk("counted");
        let store = store.with_caller("flywheel");
        store.search("nothing", &SearchFilter::default()).unwrap();
        store.query("SELECT 1").unwrap();
        let owner = store.with_caller("owner");
        owner.query("SELECT 1").unwrap();
        let counted: Vec<(String, String, i64)> = owner
            .conn
            .prepare("SELECT role, kind, rows FROM lookups ORDER BY id")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(
            counted,
            vec![
                ("flywheel".to_string(), "search".to_string(), 0),
                ("flywheel".to_string(), "query".to_string(), 1)
            ]
        );
        let store = owner.with_caller("flywheel");
        store.query("SELECT 1 WHERE 0").unwrap();
        store.record_lookup("session show", 2).unwrap();
        let [today] = store
            .cost_days(&["flywheel"], 1)
            .unwrap()
            .try_into()
            .unwrap();
        assert_eq!(
            (
                today.searches,
                today.queries,
                today.lookups_empty,
                today.session_shows
            ),
            (1, 2, 2, 1)
        );
    }
}
