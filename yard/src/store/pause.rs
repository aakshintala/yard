//! Pause: launching's pause as stored, so a restarted `yardd` is still
//! paused (`docs/design/settings.md`, "Pause outlives a restart"), and
//! each repo's own pause beside it ("A pause for one repo").

use rusqlite::{OptionalExtension, params};

use super::{Store, StoreError};
use crate::values::ids::Timestamp;

/// A stored pause: who paused, why and since when.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Pause {
    pub(crate) by: String,
    pub(crate) reason: Option<String>,
    pub(crate) since: Timestamp,
}

impl Store {
    /// Store an owner pause with this reason, at the store's current time.
    /// Call only when the daemon is stopped: it is the store's sole writer.
    pub fn pause_as_owner(&self, reason: &str) -> Result<(), StoreError> {
        self.set_pause(&Pause {
            by: "owner".into(),
            reason: Some(reason.into()),
            since: self.now(),
        })
    }

    /// Store `pause`, replacing any pause stored before.
    pub(crate) fn set_pause(&self, pause: &Pause) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO pause (id, paused_by, reason, since) VALUES (1, ?1, ?2, ?3)
             ON CONFLICT (id) DO UPDATE SET paused_by = ?1, reason = ?2, since = ?3",
            params![pause.by, pause.reason, pause.since.0],
        )?;
        Ok(())
    }

    /// Forget the stored pause, if there is one.
    pub(crate) fn clear_pause(&self) -> Result<(), StoreError> {
        self.conn.execute("DELETE FROM pause", [])?;
        Ok(())
    }

    /// The stored pause, or `None` when launching is not paused.
    pub(crate) fn pause(&self) -> Result<Option<Pause>, StoreError> {
        let pause = self
            .conn
            .query_row(
                "SELECT paused_by, reason, since FROM pause WHERE id = 1",
                [],
                |row| {
                    Ok(Pause {
                        by: row.get(0)?,
                        reason: row.get(1)?,
                        since: Timestamp(row.get(2)?),
                    })
                },
            )
            .optional()?;
        Ok(pause)
    }

    /// Store `pause` for `repo`, replacing any pause of that repo.
    pub(crate) fn set_repo_pause(&self, repo: &str, pause: &Pause) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO repo_pauses (repo, paused_by, reason, since) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (repo) DO UPDATE SET paused_by = ?2, reason = ?3, since = ?4",
            params![repo, pause.by, pause.reason, pause.since.0],
        )?;
        Ok(())
    }

    /// Forget `repo`'s stored pause, if it has one.
    pub(crate) fn clear_repo_pause(&self, repo: &str) -> Result<(), StoreError> {
        self.conn
            .execute("DELETE FROM repo_pauses WHERE repo = ?1", params![repo])?;
        Ok(())
    }

    /// Each paused repo with its stored pause, by repo name.
    pub(crate) fn repo_pauses(
        &self,
    ) -> Result<std::collections::BTreeMap<String, Pause>, StoreError> {
        let mut statement = self
            .conn
            .prepare("SELECT repo, paused_by, reason, since FROM repo_pauses")?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                Pause {
                    by: row.get(1)?,
                    reason: row.get(2)?,
                    since: Timestamp(row.get(3)?),
                },
            ))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testing::store;

    #[test]
    fn a_pause_is_kept_replaced_and_cleared() {
        let (store, _) = store();
        assert_eq!(store.pause().unwrap(), None);
        let first = Pause {
            by: "flywheel".to_string(),
            reason: Some("maintenance".to_string()),
            since: Timestamp(5),
        };
        store.set_pause(&first).unwrap();
        assert_eq!(store.pause().unwrap(), Some(first));
        let second = Pause {
            by: "owner".to_string(),
            reason: None,
            since: Timestamp(5),
        };
        store.set_pause(&second).unwrap();
        assert_eq!(store.pause().unwrap(), Some(second));
        store.clear_pause().unwrap();
        assert_eq!(store.pause().unwrap(), None);
    }

    #[test]
    fn a_repo_pause_is_kept_per_repo_beside_the_global_one() {
        let (store, _) = store();
        assert!(store.repo_pauses().unwrap().is_empty());
        let pause = |by: &str, reason: Option<&str>| Pause {
            by: by.to_string(),
            reason: reason.map(str::to_string),
            since: Timestamp(7),
        };
        store
            .set_repo_pause("acme/a", &pause("owner", Some("backing out")))
            .unwrap();
        store
            .set_repo_pause("acme/b", &pause("admin", None))
            .unwrap();
        store
            .set_repo_pause("acme/a", &pause("flywheel", Some("again")))
            .unwrap();
        let held = store.repo_pauses().unwrap();
        assert_eq!(held.len(), 2);
        assert_eq!(held["acme/a"], pause("flywheel", Some("again")));
        assert_eq!(store.pause().unwrap(), None);
        store.clear_repo_pause("acme/a").unwrap();
        let held = store.repo_pauses().unwrap();
        assert_eq!(held.keys().collect::<Vec<_>>(), ["acme/b"]);
    }

    /// A restarted `yardd` takes both pauses up from the store, each as it
    /// was kept, and a repo's holds launching with the global one off.
    #[test]
    fn a_fresh_state_restores_the_global_and_repo_pauses_from_the_store() {
        let (store, _) = store();
        let repo_pause = Pause {
            by: "owner".to_string(),
            reason: Some("backing out".to_string()),
            since: Timestamp(7),
        };
        store.set_repo_pause("acme/a", &repo_pause).unwrap();
        let mut state = crate::service::State::default();
        state.restore_pause(&store).unwrap();
        assert!(!state.paused, "the global pause was never set");
        assert_eq!(state.paused_repos["acme/a"], repo_pause);
        assert!(state.launch_paused("acme/a"));
        assert!(!state.launch_paused("acme/b"));
        let global = Pause {
            by: "admin".to_string(),
            reason: Some("maintenance".to_string()),
            since: Timestamp(9),
        };
        store.set_pause(&global).unwrap();
        let mut state = crate::service::State::default();
        state.restore_pause(&store).unwrap();
        assert!(state.paused);
        assert_eq!(state.paused_repos["acme/a"], repo_pause);
    }
}
