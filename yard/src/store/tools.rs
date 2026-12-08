//! Tools deploys and each job's tools version (`docs/design/worker.md`,
//! section 9).

use rusqlite::{OptionalExtension, params};

use super::{Store, StoreError};
use crate::types::{JobId, TicketId, Timestamp};

/// One deploy of the tools repo: the `n`th asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolsWanted {
    pub n: i64,
    pub repo: String,
    pub sha: String,
    pub ticket: Option<TicketId>,
    pub pr: Option<i64>,
    pub by: String,
    pub at: Timestamp,
}

/// An unfinished job, its ticket and the version it runs with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobOnTools {
    pub job: JobId,
    pub ticket: TicketId,
    pub host: String,
    pub version: String,
}

/// A `yard job retool` asked for, written before the worker moves the link.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ToolsMove {
    /// The version asked for; none for `current`.
    pub to: Option<String>,
    pub by: String,
    pub why: String,
}

fn wanted_from(row: &rusqlite::Row) -> rusqlite::Result<ToolsWanted> {
    Ok(ToolsWanted {
        n: row.get(0)?,
        repo: row.get(1)?,
        sha: row.get(2)?,
        ticket: row.get::<_, Option<i64>>(3)?.map(TicketId),
        pr: row.get(4)?,
        by: row.get(5)?,
        at: Timestamp(row.get(6)?),
    })
}

const WANTED_COLUMNS: &str = "n, repo, sha, ticket, pr, by, at";

impl Store {
    /// Set the tools repo: each `merge.done` of a ticket in it appends a
    /// deploy in the same transaction.
    pub fn with_tools_repo(mut self, repo: Option<String>) -> Store {
        self.tools_repo = repo;
        self
    }

    /// Ask for a deploy of `repo` at `sha`; returns its number.
    pub fn want_tools(
        &self,
        repo: &str,
        sha: &str,
        ticket: Option<TicketId>,
        pr: Option<i64>,
        by: &str,
    ) -> Result<i64, StoreError> {
        Ok(self.conn.query_row(
            "INSERT INTO tools_wanted (repo, sha, ticket, pr, by, at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6) RETURNING n",
            params![repo, sha, ticket.map(|t| t.0), pr, by, self.now().0],
            |row| row.get(0),
        )?)
    }

    /// The `merge.done` hook: a merge into the tools repo asks for a deploy
    /// of its merge commit, inside the append's transaction.
    pub(super) fn want_merged_tools(
        &self,
        ticket: TicketId,
        name: &str,
        payload: &serde_json::Value,
    ) -> Result<(), StoreError> {
        let Some(repo) = &self.tools_repo else {
            return Ok(());
        };
        if name != "merge.done" || self.ticket(ticket)?.repo != *repo {
            return Ok(());
        }
        let Some(sha) = payload["commit"].as_str() else {
            return Ok(());
        };
        self.want_tools(repo, sha, Some(ticket), payload["pr"].as_i64(), "merge")?;
        Ok(())
    }

    /// The newest deploy asked for.
    pub fn newest_tools(&self) -> Result<Option<ToolsWanted>, StoreError> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {WANTED_COLUMNS} FROM tools_wanted ORDER BY n DESC LIMIT 1"),
                [],
                wanted_from,
            )
            .optional()?)
    }

    /// Deploy `n`.
    pub fn tools_wanted(&self, n: i64) -> Result<Option<ToolsWanted>, StoreError> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {WANTED_COLUMNS} FROM tools_wanted WHERE n = ?1"),
                [n],
                wanted_from,
            )
            .optional()?)
    }

    /// Every deploy before `n` whose note is not posted, oldest first: one a
    /// newer deploy replaced before every host answered.
    pub fn tools_unnoted_before(&self, n: i64) -> Result<Vec<ToolsWanted>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {WANTED_COLUMNS} FROM tools_wanted
             WHERE n < ?1 AND n NOT IN (SELECT n FROM tools_deployed) ORDER BY n"
        ))?;
        let wanted = statement
            .query_map([n], wanted_from)?
            .collect::<Result<_, _>>()?;
        Ok(wanted)
    }

    /// Whether deploy `n`'s note is posted.
    pub fn tools_noted(&self, n: i64) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM tools_deployed WHERE n = ?1)",
            [n],
            |row| row.get(0),
        )?)
    }

    /// Mark deploy `n`'s note posted, with the hosts that had not answered.
    pub fn note_tools(&self, n: i64, unanswered: &[String]) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT OR IGNORE INTO tools_deployed (n, unanswered, at) VALUES (?1, ?2, ?3)",
            params![n, serde_json::to_string(unanswered)?, self.now().0],
        )?;
        Ok(())
    }

    /// Record the version `job` runs with, and the harnesses whose skills
    /// it does not pin.
    pub fn set_job_tools(
        &self,
        job: JobId,
        version: &str,
        unpinned: &[String],
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO job_tools (job_id, version, unpinned) VALUES (?1, ?2, ?3)
             ON CONFLICT (job_id) DO UPDATE SET version = ?2, unpinned = ?3",
            params![job.0, version, serde_json::to_string(unpinned)?],
        )?;
        Ok(())
    }

    /// The version `job` runs with and its unpinned harnesses; none for an
    /// unpinned job.
    pub fn job_tools(&self, job: JobId) -> Result<Option<(String, Vec<String>)>, StoreError> {
        let row: Option<(String, String)> = self
            .conn
            .query_row(
                "SELECT version, unpinned FROM job_tools WHERE job_id = ?1",
                [job.0],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        match row {
            Some((version, unpinned)) => Ok(Some((version, serde_json::from_str(&unpinned)?))),
            None => Ok(None),
        }
    }

    /// Write down the move of `job` that is about to reach its worker.
    pub fn begin_job_move(&self, job: JobId, moving: &ToolsMove) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE job_tools SET moving = ?2 WHERE job_id = ?1",
            params![job.0, serde_json::to_string(moving)?],
        )?;
        Ok(())
    }

    /// The move of `job` written down and not yet recorded.
    pub fn job_move(&self, job: JobId) -> Result<Option<ToolsMove>, StoreError> {
        let row: Option<Option<String>> = self
            .conn
            .query_row(
                "SELECT moving FROM job_tools WHERE job_id = ?1",
                [job.0],
                |row| row.get(0),
            )
            .optional()?;
        match row.flatten() {
            Some(text) => Ok(Some(serde_json::from_str(&text)?)),
            None => Ok(None),
        }
    }

    /// Clear the move of `job`: it is recorded, or it never reached the link.
    pub fn end_job_move(&self, job: JobId) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE job_tools SET moving = NULL WHERE job_id = ?1",
            [job.0],
        )?;
        Ok(())
    }

    /// Every unfinished job with a move written down and not recorded.
    pub fn moving_jobs(&self) -> Result<Vec<JobId>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT job_tools.job_id FROM job_tools JOIN jobs ON jobs.id = job_tools.job_id
             WHERE job_tools.moving IS NOT NULL AND jobs.state IS NULL ORDER BY jobs.id",
        )?;
        let jobs = statement
            .query_map([], |row| Ok(JobId(row.get(0)?)))?
            .collect::<Result<_, _>>()?;
        Ok(jobs)
    }

    /// Every unfinished pinned job, oldest first.
    pub fn unfinished_pinned_jobs(&self) -> Result<Vec<JobOnTools>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT jobs.id, runs.ticket_id, runs.host, job_tools.version FROM jobs
             JOIN runs ON runs.id = jobs.run_id
             JOIN job_tools ON job_tools.job_id = jobs.id
             WHERE jobs.state IS NULL ORDER BY jobs.id",
        )?;
        let jobs = statement
            .query_map([], |row| {
                Ok(JobOnTools {
                    job: JobId(row.get(0)?),
                    ticket: TicketId(row.get(1)?),
                    host: row.get(2)?,
                    version: row.get(3)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(jobs)
    }

    /// The harnesses whose skills some unfinished job does not pin.
    pub fn unpinned_harnesses(&self) -> Result<Vec<String>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT job_tools.unpinned FROM job_tools JOIN jobs ON jobs.id = job_tools.job_id
             WHERE jobs.state IS NULL",
        )?;
        let rows: Vec<String> = statement
            .query_map([], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        let mut harnesses = std::collections::BTreeSet::new();
        for row in rows {
            let names: Vec<String> = serde_json::from_str(&row)?;
            harnesses.extend(names);
        }
        Ok(harnesses.into_iter().collect())
    }
}

#[cfg(test)]
mod tests {
    use crate::store::testing;

    #[test]
    fn a_merge_into_the_tools_repo_wants_its_commit_in_the_same_append() {
        let store = testing::store()
            .0
            .with_tools_repo(Some("example/widgets".to_string()));
        let ticket = testing::ticket(&store, "t", &[]);
        assert_eq!(store.newest_tools().unwrap(), None);
        let payload = serde_json::json!({"pr": 7, "commit": "abc"});
        store
            .append_event(ticket.id, "merge.done", &payload)
            .unwrap();
        let wanted = store.newest_tools().unwrap().unwrap();
        assert_eq!(
            (wanted.sha.as_str(), wanted.ticket, wanted.pr),
            ("abc", Some(ticket.id), Some(7))
        );
        assert_eq!(wanted.by, "merge");
    }

    #[test]
    fn a_merge_elsewhere_wants_nothing() {
        let store = testing::store()
            .0
            .with_tools_repo(Some("o/other".to_string()));
        let ticket = testing::ticket(&store, "t", &[]);
        let payload = serde_json::json!({"pr": 7, "commit": "abc"});
        store
            .append_event(ticket.id, "merge.done", &payload)
            .unwrap();
        assert_eq!(store.newest_tools().unwrap(), None);
    }
}
