//! Per-execution-host startup-failure circuit breakers for role activations
//! (role-machines.md section 5). Shared by all roles and store connections.
//!
//! Edit for: holding, resuming and reporting a broken activation runner.

use super::cards::Card;
use super::{EndReason, Ended, PostKind, Store, StoreError};

const KEY: &str = "activation-host-held";

/// The breaker's first observation time and last startup error, if recorded.
pub type ActivationHostHold = (Option<i64>, Option<String>);

impl Store {
    /// Name the local activation runner, independently of the lane worker.
    pub fn set_activation_host(&self, host: &str) -> Result<(), StoreError> {
        self.conn
            .execute("UPDATE activation_host SET host = ?1", [host])?;
        Ok(())
    }

    /// Whether the service host's activation runner is held.
    pub fn activations_held(&self) -> Result<bool, StoreError> {
        let host = self.local_activation_host()?;
        self.activations_held_on(&host)
    }

    fn local_activation_host(&self) -> Result<String, StoreError> {
        Ok(self
            .conn
            .query_row("SELECT host FROM activation_host", [], |row| row.get(0))?)
    }

    /// Unknown hosts have no failure streak. Running jobs are still polled.
    pub fn activations_held_on(&self, host: &str) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            "SELECT COALESCE((SELECT held FROM activation_hosts WHERE host = ?1), 0)",
            [host],
            |row| row.get(0),
        )?)
    }

    /// When the startup breaker was tripped, and its last diagnostic.
    /// An older held breaker without a recorded time has an unknown time.
    pub fn activation_host_hold(
        &self,
        host: &str,
    ) -> Result<Option<ActivationHostHold>, StoreError> {
        use rusqlite::OptionalExtension;
        Ok(self
            .conn
            .query_row(
                "SELECT held_since, last_error FROM activation_hosts WHERE host = ?1 AND held = 1",
                [host],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?)
    }

    /// Explicit resume, config reload and yardd restart all reset the streak.
    pub fn resume_activations(&self) -> Result<(), StoreError> {
        self.joined(|| {
            self.conn
                .execute("UPDATE activation_hosts SET failures = 0, held = 0, held_since = NULL, last_error = NULL", [])?;
            let mut statement = self.conn.prepare("SELECT host FROM activation_hosts")?;
            let hosts = statement
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            for host in hosts {
                self.resolve_card(
                    &format!("{KEY}:{host}"),
                    "Activations resumed; the startup failure hold was cleared.",
                )?;
            }
            self.resolve_card(
                KEY,
                "Activations resumed; the startup failure hold was cleared.",
            )?;
            Ok(())
        })
    }

    /// `yard activation resume --host`: clear one machine's hold and streak.
    /// Its queued work may start again; nothing moves.
    pub fn resume_activations_on(&self, host: &str) -> Result<(), StoreError> {
        self.joined(|| {
            // A machine work is placed on, though it never failed a start.
            let known: bool = self.conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM activation_hosts WHERE host = ?1
                     UNION ALL SELECT 1 FROM activation_host WHERE host = ?1
                     UNION ALL SELECT 1 FROM role_defaults WHERE host = ?1
                     UNION ALL SELECT 1 FROM role_placements WHERE host = ?1)",
                [host],
                |row| row.get(0),
            )?;
            let listed = self.routing.role_lists.values().flatten();
            if !known && !listed.into_iter().any(|listed| listed == host) {
                return Err(StoreError::Activation(format!(
                    "no role is placed on {host}"
                )));
            }
            self.conn.execute(
                "UPDATE activation_hosts SET failures = 0, held = 0, held_since = NULL, last_error = NULL WHERE host = ?1",
                [host],
            )?;
            self.resolve_card(
                &format!("{KEY}:{host}"),
                "Activations resumed; the startup failure hold was cleared.",
            )?;
            Ok(())
        })
    }

    /// Called inside the activation-end transaction, before any failure alert.
    /// Unknown usage is not evidence of a zero-token start: only known zero
    /// (including a launch that never happened) trips the breaker.
    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn activation_host_ended(
        &self,
        reason: EndReason,
        ended: &Ended,
    ) -> Result<(), StoreError> {
        self.activation_host_ended_on(&self.local_activation_host()?, reason, ended)
    }

    pub(super) fn activation_host_ended_on(
        &self,
        host: &str,
        reason: EndReason,
        ended: &Ended,
    ) -> Result<(), StoreError> {
        if self.activations_held_on(host)? {
            return Ok(());
        }
        let failed = reason == EndReason::Failed && ended.tokens == Some(0);
        self.conn.execute(
            "INSERT INTO activation_hosts (host, failures) VALUES (?1, CASE WHEN ?2 THEN 1 ELSE 0 END)
             ON CONFLICT(host) DO UPDATE SET failures = CASE WHEN ?2 THEN failures + 1 ELSE 0 END",
            rusqlite::params![host, failed],
        )?;
        let failures: u32 = self.conn.query_row(
            "SELECT failures FROM activation_hosts WHERE host = ?1",
            [host],
            |row| row.get(0),
        )?;
        if failures < 3 {
            return Ok(());
        }
        let last = ended
            .startup_error
            .clone()
            .unwrap_or_else(|| "No stderr line was recorded.".to_string());
        self.conn.execute(
            "UPDATE activation_hosts SET held = 1, held_since = ?2, last_error = ?3 WHERE host = ?1",
            rusqlite::params![host, self.now().0, last],
        )?;
        // Remote holds are reported per waiting role after the grace period;
        // the local runner keeps its existing immediate owner card.
        if host != self.local_activation_host()? {
            return Ok(());
        }
        let card = Card {
            first: format!(
                "Activations on {host} are held after three zero-token startup failures.",
                host = crate::values::host_names::shown_host(host)
            ),
            means: "This machine's queued role activations wait; other machines and lanes are unaffected.".to_string(),
            act: vec![
                "The owner repairs the runner, then runs `yard activation resume`.".to_string(),
            ],
            controls: vec![],
            evidence: vec![last],
            detail: Some(format!(
                "Activation host: {host}\nResume: yard activation resume\nA yardd restart or config reload also clears the hold. No timed retry.",
                host = crate::values::host_names::shown_host(host)
            )),
            key: Some(format!("{KEY}:{host}")),
        };
        // Direct to the owner: routing this through a role would start the loop again.
        self.write_card(PostKind::Alert, super::posts::OWNER, None, None, &card)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testing::activation_failed_to_start as failed;
    use crate::values::clock::fake::FakeClock;
    use crate::values::ids::Timestamp;
    use std::sync::Arc;

    fn store() -> Store {
        Store::in_memory(Arc::new(FakeClock::new(Timestamp(1000)))).unwrap()
    }

    #[test]
    fn other_ends_reset_the_host_wide_streak() {
        let store = store();
        for reason in [
            EndReason::Settled,
            EndReason::Unsettled,
            EndReason::Stopped,
            EndReason::Timeout,
            EndReason::Interrupted,
        ] {
            failed(&store);
            failed(&store);
            store
                .activation_host_ended(
                    reason,
                    &Ended {
                        tokens: Some(0),
                        ..Ended::default()
                    },
                )
                .unwrap();
            assert!(!store.activations_held().unwrap());
        }
        failed(&store);
        failed(&store);
        assert!(!store.activations_held().unwrap());
        failed(&store);
        assert!(store.activations_held().unwrap());
    }

    #[test]
    fn one_owner_only_alert_contains_host_stderr_and_resume_and_drops_failure_alerts() {
        let store = store();
        store.set_activation_host("control-host").unwrap();
        for _ in 0..5 {
            failed(&store);
        }
        let posts = store
            .read_posts(&super::super::PostFilter {
                addressee: "owner",
                after: 0,
                kind: Some(PostKind::Alert),
                open_questions: false,
            })
            .unwrap();
        assert_eq!(posts.len(), 1);
        let text = format!(
            "{} {}",
            posts[0].body,
            posts[0].detail.as_deref().unwrap_or_default()
        );
        assert!(text.contains("control-host"));
        assert!(text.contains("claude: Permission denied (os error 13)"));
        assert!(text.contains("yard activation resume"));
        assert_eq!(
            store.activation_host_hold("control-host").unwrap(),
            Some((
                Some(1000),
                Some("claude: Permission denied (os error 13)".to_string())
            ))
        );
        let key = format!("{KEY}:control-host");
        assert!(store.open_card(&key).unwrap().is_some());
        assert!(
            store
                .raise_alert(super::super::alerts::Raise {
                    kind: super::super::alerts::AlertKind::ActivationFailed,
                    key: "test-failure".to_string(),
                    card: super::super::cards::failed_twice_card(
                        "flywheel",
                        "control-host",
                        vec![],
                        "failed",
                        Some("surveyor"),
                        &Default::default(),
                    ),
                    ticket: None,
                    subject: Some("flywheel".to_string()),
                    away: None,
                })
                .unwrap()
                .is_none()
        );
        assert!(store.open_alert("test-failure").unwrap().is_none());
        store.resume_activations().unwrap();
        assert!(!store.activations_held().unwrap());
        assert_eq!(store.activation_host_hold("control-host").unwrap(), None);
        assert!(store.open_card(&key).unwrap().is_none());
        failed(&store);
        failed(&store);
        assert!(!store.activations_held().unwrap());
        failed(&store);
        assert!(store.activations_held().unwrap());
        store.start_yardd_run_of("1.0.0+aaaaaaaaaaaa").unwrap();
        assert!(!store.activations_held().unwrap());
        failed(&store);
        assert!(!store.activations_held().unwrap());
    }

    #[test]
    fn a_remote_breaker_records_the_last_error_without_an_immediate_owner_card() {
        let store = store();
        store.set_activation_host("control-host").unwrap();
        for error in ["first failure", "second failure", "last failure"] {
            store
                .activation_host_ended_on(
                    "other",
                    EndReason::Failed,
                    &Ended {
                        tokens: Some(0),
                        startup_error: Some(error.into()),
                        ..Ended::default()
                    },
                )
                .unwrap();
        }
        assert!(store.activations_held_on("other").unwrap());
        assert_eq!(
            store.activation_host_hold("other").unwrap(),
            Some((Some(1000), Some("last failure".into())))
        );
        assert!(
            store
                .open_card_for("activation-host-held:other", true)
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .read_posts(&super::super::PostFilter {
                    addressee: "owner",
                    after: 0,
                    kind: Some(PostKind::Alert),
                    open_questions: false,
                })
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn hold_is_shared_by_database_connections() {
        let dir = crate::store::testing::TempDir::new("activation-host", "connections");
        let path = dir.join("yard.db");
        let clock = Arc::new(FakeClock::new(Timestamp(1000)));
        let first = Store::open(&path, clock.clone()).unwrap();
        let second = Store::open(&path, clock).unwrap();
        failed(&first);
        failed(&second);
        failed(&first);
        assert!(second.activations_held().unwrap());
        second.resume_activations().unwrap();
        assert!(!first.activations_held().unwrap());
    }
}
