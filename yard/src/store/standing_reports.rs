//! The standing reports roles write (console-api.md, "Standing reports"): a
//! row a write, never changed. Edited for what a write keeps and which row a
//! read takes. The file's shape is `service/console/reports/standing.rs`'s.

use rusqlite::OptionalExtension;
use serde_json::Value;

use super::{Store, StoreError};
use crate::values::ids::Timestamp;

/// One written report.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct StandingReport {
    pub(crate) by: String,
    pub(crate) at: Timestamp,
    pub(crate) body: Value,
}

impl Store {
    /// Keeps `body` as `repo`'s report, written by `by` now.
    pub(crate) fn write_report(
        &self,
        repo: &str,
        by: &str,
        body: &Value,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO reports (repo, \"by\", at, body) VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![repo, by, self.now().0, body.to_string()],
        )?;
        Ok(())
    }

    /// `repo`'s newest report, when it has one.
    pub(crate) fn latest_report(&self, repo: &str) -> Result<Option<StandingReport>, StoreError> {
        let row = self
            .conn
            .query_row(
                "SELECT \"by\", at, body FROM reports WHERE repo = ?1
                 ORDER BY at DESC, rowid DESC LIMIT 1",
                [repo],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                },
            )
            .optional()?;
        row.map(|(by, at, body)| {
            let body = serde_json::from_str(&body)?;
            Ok(StandingReport {
                by,
                at: Timestamp(at),
                body,
            })
        })
        .transpose()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Barrier};

    use serde_json::json;

    use super::*;
    use crate::values::clock::fake::FakeClock;

    /// Every kept row of `repo`, oldest write first.
    fn rows(store: &Store, repo: &str) -> Vec<(i64, Value)> {
        let mut read = store
            .conn
            .prepare("SELECT at, body FROM reports WHERE repo = ?1 ORDER BY rowid")
            .unwrap();
        read.query_map([repo], |row| Ok((row.get(0)?, row.get::<_, String>(1)?)))
            .unwrap()
            .map(|row| row.unwrap())
            .map(|(at, body)| (at, serde_json::from_str(&body).unwrap()))
            .collect()
    }

    /// The clock stands still, so all the writes carry one time.
    #[test]
    fn two_writes_at_once_both_stay_and_the_last_stored_is_the_newest() {
        let dir = crate::store::testing::TempDir::new("store-reports", "at-once");
        let path = dir.join("yard.db");
        let clock = Arc::new(FakeClock::new(Timestamp(1_000)));
        let store = Store::open(&path, clock.clone()).unwrap();
        store
            .write_report("a/b", "flywheel", &json!({"n": "first"}))
            .unwrap();
        let barrier = Arc::new(Barrier::new(2));
        let threads: Vec<_> = (0..2)
            .map(|n| {
                let (path, clock, barrier) = (path.clone(), clock.clone(), barrier.clone());
                std::thread::spawn(move || {
                    let store = Store::open(&path, clock).unwrap();
                    barrier.wait();
                    store.write_report("a/b", "flywheel", &json!({ "n": n }))
                })
            })
            .collect();
        for thread in threads {
            thread.join().unwrap().unwrap();
        }

        let kept = rows(&store, "a/b");
        assert_eq!(kept.len(), 3, "{kept:?}");
        assert!(kept.iter().all(|(at, _)| *at == kept[0].0), "{kept:?}");
        for body in [json!({"n": "first"}), json!({"n": 0}), json!({"n": 1})] {
            assert!(kept.iter().any(|(_, k)| *k == body), "{body}: {kept:?}");
        }
        // One time on them all: the last one stored is the newest.
        let latest = store.latest_report("a/b").unwrap().unwrap();
        assert_eq!(latest.body, kept[2].1);
        store
            .write_report("a/b", "admin", &json!({"n": "last"}))
            .unwrap();
        let latest = store.latest_report("a/b").unwrap().unwrap();
        assert_eq!(latest.body, json!({"n": "last"}));
        assert_eq!(rows(&store, "a/b").len(), 4);
    }
}
