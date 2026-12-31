//! What `yard find` was asked and answered (`docs/design/roles.md`, section
//! 10).
//!
//! Holds: The `finds` table, and whether the asking session then read a
//! source of its answer anyway, from its session log.
//!
//! Edit it for: What is recorded of a find. What counts as reading its source
//! again is `finds/reads.rs`.

use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::Value;

mod reads;

use super::{Store, StoreError};
use crate::values::ids::{TicketId, Timestamp};

/// One line a find's answer rests on: `ref` is `<path>:<line>`, `t-<n>`,
/// `post:<id>` or `decision:<id>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FindSource {
    #[serde(rename = "ref")]
    pub reference: String,
    pub quote: String,
}

/// A find as its caller reports it. Who asked and when are the store's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewFind {
    /// The harness session that asked, when a session did.
    pub session: Option<String>,
    /// The activation that asked, whose session log is found by its job
    /// where the harness names no session.
    #[serde(default)]
    pub activation: Option<i64>,
    pub ticket: Option<TicketId>,
    pub repo: Option<String>,
    pub question: String,
    pub answer: String,
    /// What the finder's run cost, in millionths of a dollar.
    pub cost_micro_usd: Option<i64>,
    pub ms: i64,
    pub sources: Vec<FindSource>,
}

/// A recorded find.
#[derive(Debug, Clone, Serialize)]
pub struct Find {
    pub id: i64,
    pub at: Timestamp,
    pub by: String,
    #[serde(flatten)]
    pub find: NewFind,
    /// The answer's length in characters.
    pub chars: i64,
    /// Whether the session then read one of the sources itself; `None` when
    /// no log of the session says.
    pub reread: Option<bool>,
}

impl Store {
    pub fn record_find(&self, find: &NewFind) -> Result<i64, StoreError> {
        self.conn.execute(
            "INSERT INTO finds (at, by, session, ticket, repo, question, answer, chars,
                                cost_micro_usd, ms, sources, activation)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                self.now().0,
                self.caller.as_deref().unwrap_or("admin"),
                find.session,
                find.ticket.map(|ticket| ticket.0),
                find.repo,
                find.question,
                find.answer,
                find.answer.chars().count() as i64,
                find.cost_micro_usd,
                find.ms,
                serde_json::to_string(&find.sources).unwrap_or_else(|_| "[]".to_string()),
                find.activation,
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// The last `limit` finds, newest first. A role sees only its own, since
    /// an answer may quote its journal; the owner and admin see all.
    pub fn finds(&self, limit: u32) -> Result<Vec<Find>, StoreError> {
        let reader = self
            .caller
            .as_deref()
            .filter(|name| !matches!(*name, super::OWNER | "admin"));
        let mut statement = self.conn.prepare(
            "SELECT id, at, by, session, ticket, repo, question, answer, chars,
                    cost_micro_usd, ms, sources, activation
             FROM finds WHERE ?1 IS NULL OR by = ?1 ORDER BY id DESC LIMIT ?2",
        )?;
        let mut finds = statement
            .query_map(params![reader, limit], |row| {
                let sources: String = row.get(11)?;
                Ok(Find {
                    id: row.get(0)?,
                    at: Timestamp(row.get(1)?),
                    by: row.get(2)?,
                    find: NewFind {
                        session: row.get(3)?,
                        activation: row.get(12)?,
                        ticket: row.get::<_, Option<_>>(4)?.map(TicketId),
                        repo: row.get(5)?,
                        question: row.get(6)?,
                        answer: row.get(7)?,
                        cost_micro_usd: row.get(9)?,
                        ms: row.get(10)?,
                        sources: serde_json::from_str(&sources).unwrap_or_default(),
                    },
                    chars: row.get(8)?,
                    reread: None,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        for find in &mut finds {
            find.reread = self.find_reread(find)?;
        }
        Ok(finds)
    }

    fn find_reread(&self, find: &Find) -> Result<Option<bool>, StoreError> {
        let (session, activation) = (&find.find.session, find.find.activation);
        if session.is_none() && activation.is_none() {
            return Ok(None);
        }
        let mut statement = self.conn.prepare(
            "SELECT e.at, e.text, e.meta FROM session_events e
             JOIN session_runs r ON r.id = e.run
             WHERE e.kind = 'tool' AND (r.session_id = ?1
                 OR r.job = (SELECT key FROM activations WHERE id = ?2))",
        )?;
        let calls = statement
            .query_map(params![session, activation], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        if calls.is_empty() {
            return Ok(None);
        }
        Ok(Some(calls.iter().any(|(at, input, meta)| {
            let meta: Value = serde_json::from_str(meta).unwrap_or_default();
            let tool = meta["name"].as_str().unwrap_or_default();
            *at > find.at.0
                && find
                    .find
                    .sources
                    .iter()
                    .any(|source| reads::reads(tool, input, &source.reference))
        })))
    }
}

#[cfg(test)]
mod tests;
