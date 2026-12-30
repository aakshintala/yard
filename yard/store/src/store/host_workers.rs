//! The last worker a remote host sent, kept across a `yardd` restart
//! (console-api.md, Amendment 23, D-489-1).

use rusqlite::{OptionalExtension, params};

use super::{Store, StoreError};

/// What a host's worker last sent of itself, and when it went away.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostWorker {
    pub version: String,
    pub threads: Option<u32>,
    /// When its connection last dropped, in ms since the epoch; `None` while
    /// it is connected.
    pub down_at: Option<i64>,
}

impl Store {
    /// Repositories granting access without factory work, validated by the opener.
    pub fn with_access_only(mut self, repos: std::collections::BTreeSet<String>) -> Store {
        self.access_only = repos;
        self
    }

    /// Whether this opening grants access without factory work for the repo.
    pub fn repo_access_only(&self, repo: &str) -> bool {
        self.access_only.contains(repo)
    }
    /// The store with the hosts that run inside `yardd`, which never
    /// register a worker.
    pub fn with_local_hosts(mut self, hosts: std::collections::BTreeSet<String>) -> Store {
        self.local_hosts = hosts;
        self
    }

    /// A worker registered on `host` with `version`: it is connected, so no
    /// time it went away; the threads it sent before are no longer known.
    pub fn worker_registered(&self, host: &str, version: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO host_workers (host, version, threads, down_at) VALUES (?1, ?2, NULL, NULL)
             ON CONFLICT(host) DO UPDATE SET version = ?2, threads = NULL, down_at = NULL",
            params![host, version],
        )?;
        Ok(())
    }

    /// `host`'s worker sent a `capacity` with `threads`.
    pub fn worker_threads(
        &self,
        host: &str,
        threads: Option<u32>,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE host_workers SET threads = ?2 WHERE host = ?1",
            params![host, threads],
        )?;
        Ok(())
    }

    /// `host`'s worker went away at `at`, in ms since the epoch.
    pub fn worker_gone(&self, host: &str, at: i64) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE host_workers SET down_at = ?2 WHERE host = ?1",
            params![host, at],
        )?;
        Ok(())
    }

    /// The last worker `host` sent, or `None` if it never registered.
    pub fn host_worker(&self, host: &str) -> Result<Option<HostWorker>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT version, threads, down_at FROM host_workers WHERE host = ?1",
                params![host],
                |row| {
                    Ok(HostWorker {
                        version: row.get(0)?,
                        threads: row.get(1)?,
                        down_at: row.get(2)?,
                    })
                },
            )
            .optional()?)
    }

    /// Whether `host` can take work now: it runs inside `yardd`, or its
    /// worker has registered and has not gone away since.
    pub fn host_connected(&self, host: &str) -> Result<bool, StoreError> {
        Ok(self.local_hosts.contains(host)
            || self
                .host_worker(host)?
                .is_some_and(|worker| worker.down_at.is_none()))
    }
}
