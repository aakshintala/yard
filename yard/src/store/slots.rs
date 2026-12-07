//! Slots: how many lanes and how many builds a host may run at once.

use rusqlite::{OptionalExtension, params};
use serde::Serialize;

use super::{Store, StoreError};

/// A host's caps. Builds and checks have their own cap, apart from lanes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Caps {
    pub lanes: u32,
    pub builds: u32,
}

impl Store {
    pub fn set_caps(&self, host: &str, caps: Caps) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO slots (host, lane_cap, build_cap) VALUES (?1, ?2, ?3)
             ON CONFLICT (host) DO UPDATE SET lane_cap = ?2, build_cap = ?3",
            params![host, caps.lanes, caps.builds],
        )?;
        Ok(())
    }

    /// Set the job cap a role asked for on `host` (worker.md section 6a).
    /// It writes only the job cap: a host with no lane or build caps set by
    /// a role keeps its configured ones.
    pub fn set_job_cap(&self, host: &str, jobs: u32) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO job_caps (host, jobs) VALUES (?1, ?2)
             ON CONFLICT (host) DO UPDATE SET jobs = ?2",
            params![host, jobs],
        )?;
        Ok(())
    }

    /// The job cap a role set on `host`, or `None` when none was.
    pub fn job_cap(&self, host: &str) -> Result<Option<u32>, StoreError> {
        Ok(self
            .conn
            .query_row("SELECT jobs FROM job_caps WHERE host = ?1", [host], |row| {
                row.get(0)
            })
            .optional()?)
    }

    /// A host's caps, or `None` when none were set.
    pub fn caps(&self, host: &str) -> Result<Option<Caps>, StoreError> {
        let caps = self
            .conn
            .query_row(
                "SELECT lane_cap, build_cap FROM slots WHERE host = ?1",
                [host],
                |row| {
                    Ok(Caps {
                        lanes: row.get(0)?,
                        builds: row.get(1)?,
                    })
                },
            )
            .optional()?;
        Ok(caps)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testing::store;

    #[test]
    fn caps_are_kept_per_host_and_can_be_changed() {
        let (store, _) = store();
        assert_eq!(store.caps("test-host").unwrap(), None);

        store
            .set_caps(
                "test-host",
                Caps {
                    lanes: 4,
                    builds: 2,
                },
            )
            .unwrap();
        store
            .set_caps(
                "other-host",
                Caps {
                    lanes: 1,
                    builds: 1,
                },
            )
            .unwrap();
        store
            .set_caps(
                "test-host",
                Caps {
                    lanes: 6,
                    builds: 2,
                },
            )
            .unwrap();

        assert_eq!(
            store.caps("test-host").unwrap(),
            Some(Caps {
                lanes: 6,
                builds: 2
            })
        );
    }

    #[test]
    fn a_job_cap_is_kept_beside_the_lane_and_build_caps() {
        let (store, _) = store();
        let caps = Caps {
            lanes: 4,
            builds: 2,
        };
        assert_eq!(store.job_cap("test-host").unwrap(), None);
        store.set_job_cap("test-host", 2).unwrap();
        assert_eq!(store.job_cap("test-host").unwrap(), Some(2));
        // Setting the job cap sets no lane or build cap.
        assert_eq!(store.caps("test-host").unwrap(), None);
        // Setting the lanes keeps the job cap; setting the job cap keeps the
        // lanes.
        let raised = Caps {
            lanes: 6,
            builds: 2,
        };
        store.set_caps("test-host", raised).unwrap();
        assert_eq!(store.job_cap("test-host").unwrap(), Some(2));
        store.set_job_cap("test-host", 3).unwrap();
        assert_eq!(store.job_cap("test-host").unwrap(), Some(3));
        assert_eq!(store.caps("test-host").unwrap(), Some(raised));
        // A host with lanes set and no job cap has none.
        store.set_caps("other-host", caps).unwrap();
        assert_eq!(store.job_cap("other-host").unwrap(), None);
    }
}
