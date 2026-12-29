//! Off-host backup push lines in `yard status`.

use crate::store::{Store, StoreError, shown_at};

pub(super) fn text(store: &Store, destinations: &[String]) -> Result<String, StoreError> {
    if destinations.is_empty() {
        return Ok("\noff-host push: no destination configured".into());
    }
    let pushes = store.backup_pushes(destinations)?;
    let mut text = String::new();
    for destination in destinations {
        let own = || {
            pushes
                .iter()
                .rev()
                .filter(|push| push.destination == *destination)
        };
        let last_good = own()
            .find(|push| push.ok)
            .map_or_else(|| "never".to_string(), |push| shown_at(push.at));
        let failed = if own().next().is_some_and(|push| !push.ok) {
            "; latest push failed"
        } else {
            ""
        };
        text += &format!("\noff-host push {destination}: last successful push {last_good}{failed}");
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::super::status;
    use crate::config::Config;
    use crate::ports::clock::{Clock, fake::FakeClock};
    use crate::service::Shared;
    use crate::store::{BackupPushed, Store};
    use crate::types::Timestamp;
    use std::sync::Arc;

    #[test]
    fn status_shows_each_destinations_last_good_push_and_latest_failure() {
        let dir = crate::testing::TempDir::new("status", "backup-push");
        let mut config =
            Config::parse(&crate::config::testing::full("yard.db"), dir.path()).unwrap();
        let clock: Arc<dyn Clock> = Arc::new(FakeClock::new(Timestamp(1_767_312_000_000)));
        let store = Store::open_configured(&config, clock.clone()).unwrap();
        let shared = Shared::new(1);
        let read = |config: &Config| status(config, &clock, &shared).unwrap().1;
        assert!(read(&config).contains("off-host push: no destination configured"));
        config.service.backup_push = vec!["one".into(), "two".into()];
        let text = read(&config);
        assert!(text.contains("off-host push one: last successful push never"));
        assert!(text.contains("off-host push two: last successful push never"));
        let record = |destination: &str, ok: bool, at: i64| {
            store
                .record_backup_pushed(&BackupPushed {
                    destination: destination.into(),
                    file: "copy".into(),
                    ok,
                    error: (!ok).then(|| "failed".into()),
                    at: Timestamp(at),
                })
                .unwrap();
        };
        record("one", true, 1_767_268_800_000); // 2026-01-01 12:00 UTC
        let text = read(&config);
        assert!(text.contains("off-host push one: last successful push 2026-01-01"));
        assert!(!text.contains("latest push failed"));
        record("one", false, 1_767_355_200_000); // next day
        record("two", false, 1_767_355_200_000);
        let text = read(&config);
        assert!(text.lines().any(|line| {
            line.starts_with("off-host push one: last successful push 2026-01-01")
                && line.ends_with("; latest push failed")
        }));
        assert!(text.contains("off-host push two: last successful push never; latest push failed"));
    }
}
