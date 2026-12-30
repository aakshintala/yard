//! The owner-side activation host's startup-failure circuit breaker
//! (roles.md, t-1292). Shared by all roles and store connections.
//!
//! Edit for: holding, resuming and reporting a broken activation runner.

use super::cards::Card;
use super::{EndReason, Ended, PostKind, Store, StoreError};

const KEY: &str = "activation-host-held";

impl Store {
    /// Name the local activation runner, independently of the lane worker.
    pub(crate) fn set_activation_host(&self, host: &str) -> Result<(), StoreError> {
        self.conn
            .execute("UPDATE activation_host SET host = ?1", [host])?;
        Ok(())
    }

    /// No activation, including a manual start, may launch while held.
    pub(crate) fn activations_held(&self) -> Result<bool, StoreError> {
        Ok(self
            .conn
            .query_row("SELECT held FROM activation_host", [], |row| row.get(0))?)
    }

    /// Explicit resume, config reload and yardd restart all reset the streak.
    pub(crate) fn resume_activations(&self) -> Result<(), StoreError> {
        self.joined(|| {
            self.conn
                .execute("UPDATE activation_host SET failures = 0, held = 0", [])?;
            self.resolve_card(
                KEY,
                "Activations resumed; the startup failure hold was cleared.",
            )?;
            Ok(())
        })
    }

    /// Called inside the activation-end transaction, before any failure alert.
    /// Unknown usage is not evidence of a zero-token start: only known zero
    /// (including a launch that never happened) trips the breaker.
    pub(super) fn activation_host_ended(
        &self,
        reason: EndReason,
        ended: &Ended,
    ) -> Result<(), StoreError> {
        if self.activations_held()? {
            return Ok(());
        }
        let failed = reason == EndReason::Failed && ended.tokens == Some(0);
        self.conn.execute(
            "UPDATE activation_host SET failures = CASE WHEN ?1 THEN failures + 1 ELSE 0 END",
            [failed],
        )?;
        let (host, failures): (String, u32) =
            self.conn
                .query_row("SELECT host, failures FROM activation_host", [], |row| {
                    Ok((row.get(0)?, row.get(1)?))
                })?;
        if failures < 3 {
            return Ok(());
        }
        self.conn
            .execute("UPDATE activation_host SET held = 1", [])?;
        let last = ended
            .startup_error
            .clone()
            .unwrap_or_else(|| "No stderr line was recorded.".to_string());
        let card = Card {
            first: format!(
                "Activations on {host} are held after three zero-token startup failures.",
                host = crate::config::shown_host(&host)
            ),
            means: "All roles' queued activations wait; lanes are unaffected.".to_string(),
            act: vec![
                "The owner repairs the runner, then runs `yard activation resume`.".to_string(),
            ],
            controls: vec![],
            evidence: vec![last],
            detail: Some(format!(
                "Activation host: {host}\nResume: yard activation resume\nA yardd restart or config reload also clears the hold. No timed retry.",
                host = crate::config::shown_host(&host)
            )),
            key: Some(KEY.to_string()),
        };
        // Direct to the owner: routing this through a role would start the loop again.
        self.write_card(PostKind::Alert, super::posts::OWNER, None, None, &card)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::clock::fake::FakeClock;
    use crate::types::Timestamp;
    use std::sync::Arc;

    fn store() -> Store {
        Store::in_memory(Arc::new(FakeClock::new(Timestamp(1000)))).unwrap()
    }

    fn failed(store: &Store) {
        store
            .activation_host_ended(
                EndReason::Failed,
                &Ended {
                    tokens: Some(0),
                    startup_error: Some("claude: Permission denied (os error 13)".to_string()),
                    ..Ended::default()
                },
            )
            .unwrap();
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
        assert!(
            store
                .raise_alert(super::super::alerts::Raise {
                    kind: super::super::alerts::AlertKind::ActivationFailed,
                    key: "test-failure".to_string(),
                    card: super::super::cards::failed_twice_card(
                        "flywheel",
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
        assert!(store.open_card(KEY).unwrap().is_none());
        failed(&store);
        failed(&store);
        assert!(!store.activations_held().unwrap());
        failed(&store);
        assert!(store.activations_held().unwrap());
        store.start_yardd_run().unwrap();
        assert!(!store.activations_held().unwrap());
        failed(&store);
        assert!(!store.activations_held().unwrap());
    }

    #[test]
    fn activation_resume_command_clears_the_streak_and_hold() {
        let store = store();
        let config = crate::config::Config::parse(
            &crate::config::testing::full("yard.db"),
            std::path::Path::new(""),
        )
        .unwrap();
        let command = crate::cli::Command::Activation {
            command: crate::cli::ActivationCommand::Resume,
        };
        failed(&store);
        failed(&store);
        let output =
            crate::cli::execute_store(&command, &store, &config, &mut "".as_bytes()).unwrap();
        assert_eq!(output.value, serde_json::json!({"resumed": true}));
        assert_eq!(output.text, "Activations resumed");
        failed(&store);
        assert!(!store.activations_held().unwrap());
        failed(&store);
        failed(&store);
        assert!(store.activations_held().unwrap());
        crate::cli::execute_store(&command, &store, &config, &mut "".as_bytes()).unwrap();
        assert!(!store.activations_held().unwrap());
    }

    #[test]
    fn successful_reload_clears_hold_but_a_refused_reload_does_not() {
        use crate::service::reload;
        use crate::service::reload::tests::{live, write};
        let dir = crate::testing::TempDir::new("activation-host", "reload");
        let path = write(&dir, |text| text);
        let live = live(&path);
        let store =
            Store::open_configured(&live.get(), Arc::new(FakeClock::new(Timestamp(1000)))).unwrap();
        for _ in 0..3 {
            failed(&store);
        }
        std::fs::write(&path, "not valid toml").unwrap();
        assert!(reload::reload(&live, &store, &crate::service::Shared::new(1), "admin").is_err());
        assert!(store.activations_held().unwrap());
        write(&dir, |text| text);
        reload::reload(&live, &store, &crate::service::Shared::new(1), "admin").unwrap();
        assert!(!store.activations_held().unwrap());
        failed(&store);
        assert!(!store.activations_held().unwrap());
    }

    #[test]
    fn hold_is_shared_by_database_connections() {
        let dir = crate::testing::TempDir::new("activation-host", "connections");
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
