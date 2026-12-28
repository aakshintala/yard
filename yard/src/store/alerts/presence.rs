//! Whether a role is present for the alerts it acts on (console-api.md,
//! Alerts a role acts on): a role between two waits is present, and so is
//! every role for a while after `yardd` starts, since waiters reconnect
//! after a restart.

use rusqlite::{OptionalExtension, params};

use super::ANY_REMOTE;
use crate::store::{Store, StoreError};

impl Store {
    /// `[alerts] present_minutes`, in milliseconds.
    pub(crate) fn present_ms(&self) -> i64 {
        i64::from(self.routing.alerts.present_minutes) * 60_000
    }

    /// Whether `role` is present: it has a connected `yard wait` (one from
    /// `away` does not count), `yardd` started less than `present_minutes`
    /// ago, or its last `yard wait` ended or its last write was less than
    /// `present_minutes` ago. A write is a post, or a record on a ticket
    /// that names the role as its `by` (an unpark, answer, move, note), or
    /// a decision (a ruling) the role made or acted on. All are read from
    /// the store, so a restart keeps them.
    pub(crate) fn present(&self, role: &str, away: Option<&str>) -> Result<bool, StoreError> {
        if self.connected(role, away)? || self.starting()? {
            return Ok(true);
        }
        let since = self.now().0 - self.present_ms();
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM waiters WHERE name = ?1 AND closed_at >= ?2
                   AND (?3 IS NULL OR addr IS NULL OR (?3 <> ?4 AND addr <> ?3)))
               OR EXISTS (SELECT 1 FROM posts WHERE sender = ?1 AND at >= ?2)
               OR EXISTS (SELECT 1 FROM events
                          WHERE at >= ?2 AND json_extract(payload, '$.by') = ?1)
               OR EXISTS (SELECT 1 FROM decisions
                          WHERE at >= ?2 AND coalesce(decided_by, recorded_by) = ?1)
               OR EXISTS (SELECT 1 FROM decision_events WHERE at >= ?2 AND actor = ?1)",
            params![role, since, away, ANY_REMOTE],
            |row| row.get(0),
        )?)
    }

    /// `yardd` started now: every role is present for `present_minutes`,
    /// and the alerts raised in that time are judged once it has passed
    /// ([`Store::alert_owner_quiet`]).
    pub(crate) fn service_started(&self) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO service_start (id, at, judged) VALUES (1, ?1, 0)
             ON CONFLICT (id) DO UPDATE SET at = excluded.at, judged = 0",
            [self.now().0],
        )?;
        Ok(())
    }

    /// When `yardd` last started and whether the alerts raised in the window
    /// after it have been judged; `None` when it has not started on this
    /// store.
    pub(in crate::store) fn service_start(&self) -> Result<Option<(i64, bool)>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT at, judged FROM service_start WHERE id = 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?)
    }

    /// Whether `yardd` started less than `present_minutes` ago.
    fn starting(&self) -> Result<bool, StoreError> {
        Ok(self
            .service_start()?
            .is_some_and(|(at, _)| self.now().0 < at + self.present_ms()))
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use crate::store::posts::{NewPost, PostKind};
    use crate::store::testing::{store, ticket};

    const MINUTE: Duration = Duration::from_secs(60);

    #[test]
    fn a_role_is_present_for_twenty_minutes_after_its_wait_ended() {
        let (store, clock) = store();
        let wait = store.waiter_opened("flywheel", None).unwrap();
        assert!(store.present("flywheel", None).unwrap(), "connected");
        store.waiter_closed(wait).unwrap();
        clock.advance(19 * MINUTE);
        // Another role's wait opening drops only rows past the window.
        store.waiter_opened("surveyor", None).unwrap();
        assert!(store.present("flywheel", None).unwrap());
        clock.advance(2 * MINUTE);
        assert!(!store.present("flywheel", None).unwrap(), "21 minutes on");
        assert!(!store.reachable("flywheel", None).unwrap());
    }

    #[test]
    fn a_wait_from_the_away_address_does_not_make_its_role_present() {
        let (store, clock) = store();
        let wait = store.waiter_opened("flywheel", Some("10.0.0.2")).unwrap();
        store.waiter_closed(wait).unwrap();
        clock.advance(5 * MINUTE);
        assert!(!store.present("flywheel", Some("10.0.0.2")).unwrap());
        assert!(!store.present("flywheel", Some(super::ANY_REMOTE)).unwrap());
        assert!(store.present("flywheel", Some("10.0.0.3")).unwrap());
    }

    #[test]
    fn a_post_by_the_role_makes_it_present_for_twenty_minutes() {
        let (store, clock) = store();
        assert!(!store.present("flywheel", None).unwrap());
        store
            .new_post(&NewPost {
                sender: "flywheel".to_string(),
                addressee: Some("surveyor".to_string()),
                kind: PostKind::Post,
                ticket: None,
                reply_to: None,
                body: "on it".to_string(),
            })
            .unwrap();
        clock.advance(19 * MINUTE);
        assert!(store.present("flywheel", None).unwrap());
        assert!(!store.present("surveyor", None).unwrap(), "only the writer");
        clock.advance(2 * MINUTE);
        assert!(!store.present("flywheel", None).unwrap());
    }

    #[test]
    fn a_record_on_a_ticket_by_the_role_makes_it_present() {
        let (store, clock) = store();
        let ticket = ticket(&store, "a", &[]).id;
        store
            .append_event(
                ticket,
                "park.moved",
                &serde_json::json!({ "by": "flywheel" }),
            )
            .unwrap();
        clock.advance(10 * MINUTE);
        assert!(store.present("flywheel", None).unwrap());
        assert!(!store.present("surveyor", None).unwrap());
    }

    #[test]
    fn every_role_is_present_for_twenty_minutes_after_yardd_starts() {
        let (store, clock) = store();
        store.service_started().unwrap();
        assert!(store.present("flywheel", None).unwrap());
        clock.advance(19 * MINUTE);
        assert!(store.present("flywheel", None).unwrap());
        clock.advance(MINUTE);
        assert!(!store.present("flywheel", None).unwrap());
    }

    #[test]
    fn the_last_wait_ended_survives_a_restart() {
        let (store, clock) = store();
        let wait = store.waiter_opened("flywheel", None).unwrap();
        store.waiter_closed(wait).unwrap();
        // A restart drops the waits left open, not the ones that ended.
        store.waiters_reset().unwrap();
        clock.advance(5 * MINUTE);
        assert!(store.present("flywheel", None).unwrap());
    }

    #[test]
    fn a_wait_open_at_a_restart_ended_there_and_keeps_its_role_present() {
        let (store, clock) = store();
        store.waiter_opened("flywheel", None).unwrap();
        store.waiters_reset().unwrap();
        // Its connection is gone: no grace, but it counts as a last wait.
        assert!(!store.connected("flywheel", None).unwrap());
        clock.advance(5 * MINUTE);
        assert!(store.present("flywheel", None).unwrap());
        clock.advance(16 * MINUTE);
        assert!(!store.present("flywheel", None).unwrap());
    }
}
