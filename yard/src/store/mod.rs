//! The store: the SQLite database and the only code that touches SQL.
//!
//! Each table group has its own file with its row types and its `impl Store`
//! block. The schema lives in `migrations/`, applied in order at open.

mod claims;
mod decisions;
mod events;
mod filings;
mod github_calls;
mod posts;
mod reviews;
mod runs;
mod service;
mod slots;
mod tickets;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use rusqlite::types::Type;
use rusqlite::{Connection, Row, Transaction, TransactionBehavior};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::ports::clock::Clock;
use crate::types::{TicketId, Timestamp};

pub use claims::{Claim, Held};
pub use decisions::{Decision, DecisionKind};
pub use events::EventRow;
pub use github_calls::GithubCall;
pub use posts::{NewPost, Post, PostFilter, PostKind};
pub use reviews::{Finding, FindingState, ReviewKind, Verdict};
pub use runs::{Job, Run};
pub use service::{Spend, UnfinishedJob};
pub use slots::Caps;
pub use tickets::{NewTicket, Ticket, TicketKind, TicketState};

/// Applied in order at open; `PRAGMA user_version` counts how many have run.
/// Add a file and a line here. Never edit a migration that has merged.
const MIGRATIONS: &[&str] = &[
    include_str!("migrations/0001_tickets.sql"),
    include_str!("migrations/0002_claims.sql"),
    include_str!("migrations/0003_runs.sql"),
    include_str!("migrations/0004_events.sql"),
    include_str!("migrations/0005_slots.sql"),
    include_str!("migrations/0006_reviews.sql"),
    include_str!("migrations/0007_github_calls.sql"),
    include_str!("migrations/0008_decisions.sql"),
    include_str!("migrations/0009_job_models.sql"),
    include_str!("migrations/0010_role_decisions.sql"),
    include_str!("migrations/0011_tiers.sql"),
    include_str!("migrations/0012_job_commits.sql"),
    include_str!("migrations/0013_posts.sql"),
];

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("sqlite: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("the database could not be put in WAL mode (journal mode is {0})")]
    NotWal(String),
    #[error("the database has schema version {found}; this build knows up to {known}")]
    SchemaTooNew { found: i64, known: usize },
    #[error("ticket {0} does not exist")]
    NoTicket(TicketId),
    #[error("ticket {0} is closed")]
    Closed(TicketId),
    #[error("ticket {ticket} is blocked by {}", list(.by))]
    Blocked { ticket: TicketId, by: Vec<TicketId> },
    #[error("ticket {ticket} is claimed by {holder} until {}", .expires_at.0)]
    AlreadyClaimed {
        ticket: TicketId,
        holder: String,
        expires_at: Timestamp,
    },
    #[error("ticket {ticket} cannot be blocked by {by}: {by} already waits on {ticket}")]
    Cycle { ticket: TicketId, by: TicketId },
    #[error("{holder} no longer holds the claim on ticket {ticket}")]
    ClaimLost { ticket: TicketId, holder: String },
    #[error("finding {finding} is not an open finding of ticket {ticket}")]
    NotOpen {
        ticket: TicketId,
        finding: crate::types::FindingId,
    },
    #[error("finding {finding} is not held for surveyor on ticket {ticket}")]
    NotHeld {
        ticket: TicketId,
        finding: crate::types::FindingId,
    },
    #[error("{reason}")]
    Refused { ticket: TicketId, reason: String },
    #[error(
        "\"{0}\" is not a name: use lowercase letters, digits and hyphens, starting with a letter"
    )]
    BadName(String),
    #[error("all names everyone, so it cannot be a sender")]
    ReservedSender,
    #[error("the body is blank")]
    BlankPost,
    #[error("post {0} does not exist")]
    NoPost(i64),
    #[error("an answer must name the question it replies to, with --reply-to")]
    AnswerWithoutQuestion,
    #[error("post {0} is not a question, so an answer cannot reply to it")]
    NotAQuestion(i64),
    #[error("open questions are questions: no other kind can be filtered as open")]
    OpenNotQuestion,
}

fn list(tickets: &[TicketId]) -> String {
    let names: Vec<String> = tickets.iter().map(TicketId::to_string).collect();
    names.join(", ")
}

/// The one handle on the database. Every method is one transaction.
pub struct Store {
    conn: Connection,
    clock: Arc<dyn Clock>,
}

impl Store {
    /// Open, or create, the database file in WAL mode and bring its schema up
    /// to date.
    pub fn open(path: &Path, clock: Arc<dyn Clock>) -> Result<Store, StoreError> {
        let conn = Connection::open(path)?;
        let mode: String = conn.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))?;
        if mode != "wal" {
            return Err(StoreError::NotWal(mode));
        }
        Store::prepare(conn, clock)
    }

    /// A private database in memory, for tests.
    pub fn in_memory(clock: Arc<dyn Clock>) -> Result<Store, StoreError> {
        Store::prepare(Connection::open_in_memory()?, clock)
    }

    fn prepare(conn: Connection, clock: Arc<dyn Clock>) -> Result<Store, StoreError> {
        conn.busy_timeout(Duration::from_secs(5))?;
        conn.pragma_update(None, "foreign_keys", true)?;
        let store = Store { conn, clock };
        store.migrate()?;
        Ok(store)
    }

    fn migrate(&self) -> Result<(), StoreError> {
        let found: i64 = self
            .conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))?;
        let applied = usize::try_from(found)
            .ok()
            .filter(|applied| *applied <= MIGRATIONS.len())
            .ok_or(StoreError::SchemaTooNew {
                found,
                known: MIGRATIONS.len(),
            })?;
        for (version, sql) in (1_i64..).zip(MIGRATIONS).skip(applied) {
            let tx = self.transaction()?;
            tx.execute_batch(sql)?;
            tx.pragma_update(None, "user_version", version)?;
            tx.commit()?;
        }
        Ok(())
    }

    /// A transaction that takes the write lock at once, so a check followed by
    /// a write inside it is atomic.
    fn transaction(&self) -> Result<Transaction<'_>, StoreError> {
        Ok(Transaction::new_unchecked(
            &self.conn,
            TransactionBehavior::Immediate,
        )?)
    }

    /// The store's clock: the one time source a pass reads, so tests control it.
    pub fn now(&self) -> Timestamp {
        self.clock.now()
    }
}

/// The text a snake_case enum is stored as: the same word it has in JSON.
fn text<T: Serialize>(value: &T) -> Result<String, StoreError> {
    match serde_json::to_value(value)? {
        Value::String(word) => Ok(word),
        other => Err(StoreError::Json(serde::ser::Error::custom(format!(
            "{other} is not stored as text"
        )))),
    }
}

/// Read a column written by [`text`].
fn parsed<T: DeserializeOwned>(row: &Row<'_>, index: usize) -> rusqlite::Result<T> {
    let word: String = row.get(index)?;
    serde_json::from_value(Value::String(word)).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(index, Type::Text, Box::new(error))
    })
}

#[cfg(test)]
pub(crate) mod testing {
    use std::sync::Arc;

    use super::Store;
    use crate::ports::clock::fake::FakeClock;
    use crate::store::{NewTicket, Ticket, TicketKind};
    use crate::types::{TicketId, Timestamp};

    pub(crate) fn store() -> (Store, Arc<FakeClock>) {
        let clock = Arc::new(FakeClock::new(Timestamp(1_000)));
        let store = Store::in_memory(clock.clone()).unwrap();
        (store, clock)
    }

    pub(crate) fn new_ticket(title: &str, blocked_by: &[TicketId]) -> NewTicket {
        NewTicket {
            github_issue: None,
            repo: "example/widgets".to_string(),
            title: title.to_string(),
            body: String::new(),
            kind: TicketKind::Task,
            internal: false,
            tier: crate::types::Tier::Normal,
            blocked_by: blocked_by.to_vec(),
        }
    }

    pub(crate) fn ticket(store: &Store, title: &str, blocked_by: &[TicketId]) -> Ticket {
        store.new_ticket(&new_ticket(title, blocked_by)).unwrap()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::ports::clock::SystemClock;

    #[test]
    fn open_uses_wal_and_reopening_keeps_the_data() {
        let path = std::env::temp_dir().join(format!("yard-store-test-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        {
            let store = Store::open(&path, Arc::new(SystemClock)).unwrap();
            let mode: String = store
                .conn
                .query_row("PRAGMA journal_mode", [], |row| row.get(0))
                .unwrap();
            assert_eq!(mode, "wal");
            store.new_ticket(&testing::new_ticket("kept", &[])).unwrap();
        }
        let store = Store::open(&path, Arc::new(SystemClock)).unwrap();
        assert_eq!(store.list_tickets().unwrap().len(), 1);
        drop(store);
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
        }
    }

    #[test]
    fn every_migration_is_applied_once() {
        let (store, _) = testing::store();
        let version: i64 = store
            .conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(usize::try_from(version).unwrap(), MIGRATIONS.len());
        store.migrate().unwrap();
    }

    #[test]
    fn a_database_from_a_newer_build_is_refused() {
        let (store, _) = testing::store();
        store.conn.pragma_update(None, "user_version", 99).unwrap();
        assert!(matches!(
            store.migrate(),
            Err(StoreError::SchemaTooNew { found: 99, .. })
        ));
    }
}
