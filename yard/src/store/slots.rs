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
}
