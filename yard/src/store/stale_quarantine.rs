//! Quarantine entries on a repo's main that name a closed ticket
//! (`docs/design/repos.md` section 2, "Quarantine entries need an open
//! ticket", t-1228): what the merge step last read on main, for
//! `yard status` to list until each is repointed or deleted.

use rusqlite::params;
use serde::Serialize;

use super::{Store, StoreError};
use crate::values::ids::{TicketId, Timestamp};

/// One entry file on main whose first line names a closed ticket.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StaleQuarantine {
    pub repo: String,
    /// The entry file's path from the repo's root.
    pub path: String,
    pub ticket: TicketId,
    /// When the merge step first read it on main naming that ticket.
    pub(crate) since: Timestamp,
}

/// The ticket an entry file's first line names, if it names one.
pub(crate) fn entry_ticket(text: &str) -> Option<TicketId> {
    text.lines().next()?.trim().parse().ok()
}

impl Store {
    /// Replace `repo`'s stale entries with `entries` (path, ticket), as main
    /// was just read. An entry still listed keeps its `since`; one main no
    /// longer has, or that names an open ticket now, goes.
    pub(crate) fn set_stale_quarantine(
        &self,
        repo: &str,
        entries: &[(String, TicketId)],
    ) -> Result<(), StoreError> {
        let now = self.now().0;
        self.joined(|| {
            let mut kept = Vec::new();
            for (path, ticket) in entries {
                self.conn.execute(
                    "INSERT INTO stale_quarantine (repo, path, ticket, seen_at)
                     VALUES (?1, ?2, ?3, ?4)
                     ON CONFLICT (repo, path) DO UPDATE SET
                       seen_at = CASE WHEN ticket = excluded.ticket THEN seen_at
                                      ELSE excluded.seen_at END,
                       ticket = excluded.ticket",
                    params![repo, path, ticket.0, now],
                )?;
                kept.push(path.clone());
            }
            let mut statement = self
                .conn
                .prepare("SELECT path FROM stale_quarantine WHERE repo = ?1")?;
            let held: Vec<String> = statement
                .query_map([repo], |row| row.get(0))?
                .collect::<Result<_, _>>()?;
            for path in held.iter().filter(|path| !kept.contains(path)) {
                self.conn.execute(
                    "DELETE FROM stale_quarantine WHERE repo = ?1 AND path = ?2",
                    params![repo, path],
                )?;
            }
            Ok::<_, StoreError>(())
        })
    }

    /// Every stale entry, by repo then path.
    pub fn stale_quarantine(&self) -> Result<Vec<StaleQuarantine>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT repo, path, ticket, seen_at FROM stale_quarantine ORDER BY repo, path",
        )?;
        let rows = statement
            .query_map([], |row| {
                Ok(StaleQuarantine {
                    repo: row.get(0)?,
                    path: row.get(1)?,
                    ticket: TicketId(row.get(2)?),
                    since: Timestamp(row.get(3)?),
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> Store {
        Store::in_memory(std::sync::Arc::new(
            crate::values::clock::fake::FakeClock::new(Timestamp(1)),
        ))
        .unwrap()
    }

    #[test]
    fn a_stale_entry_keeps_its_since_until_main_drops_it() {
        let store = store();
        let entry = (
            "yard/scripts/quarantine/app/a_test".to_string(),
            TicketId(9),
        );
        store
            .set_stale_quarantine("o/r", std::slice::from_ref(&entry))
            .unwrap();
        let first = store.stale_quarantine().unwrap();
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].ticket, TicketId(9));
        store.sleep(std::time::Duration::from_secs(5));
        store.set_stale_quarantine("o/r", &[entry]).unwrap();
        assert_eq!(store.stale_quarantine().unwrap(), first);
        // Another repo's rows are its own.
        store
            .set_stale_quarantine("o/other", &[("x".to_string(), TicketId(1))])
            .unwrap();
        store.set_stale_quarantine("o/r", &[]).unwrap();
        let left = store.stale_quarantine().unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].repo, "o/other");
    }
}
