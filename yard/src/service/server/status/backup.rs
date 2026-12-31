//! Off-host backup push lines in `yard status`.

use crate::store::{Store, StoreError, shown_at};

pub(super) fn text(
    store: &Store,
    destinations: &[String],
    hourly: &[String],
) -> Result<String, StoreError> {
    if destinations.is_empty() {
        return Ok("\noff-host push: no destination configured".into());
    }
    let pushes = store.backup_pushes(destinations)?;
    let mut text = String::new();
    for destination in destinations {
        let kinds = [("", false), ("hourly ", true)];
        for (kind, of_hourly) in kinds {
            if of_hourly && !hourly.contains(destination) {
                continue;
            }
            let own = || {
                pushes
                    .iter()
                    .rev()
                    .filter(|push| push.destination == *destination && push.hourly == of_hourly)
            };
            let last_good = own()
                .find(|push| push.ok)
                .map_or_else(|| "never".to_string(), |push| shown_at(push.at));
            let failed = if own().next().is_some_and(|push| !push.ok) {
                format!("; latest {kind}push failed")
            } else {
                String::new()
            };
            text += &format!(
                "\noff-host push {destination}: last successful {kind}push {last_good}{failed}"
            );
        }
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::super::status;
    use crate::StoreConfig;
    use crate::config::Config;
    use crate::ports::clock::{Clock, fake::FakeClock};
    use crate::service::Shared;
    use crate::store::{BackupPushed, Store, shown_at};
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
                    hourly: false,
                })
                .unwrap();
        };
        let first = 1_767_268_800_000; // 2026-01-01 12:00 UTC
        let second = 1_767_355_200_000; // 2026-01-02 12:00 UTC
        record("one", true, first);
        let text = read(&config);
        assert!(text.lines().any(|line| line
            == format!(
                "off-host push one: last successful push {}",
                shown_at(Timestamp(first))
            )));
        assert!(!text.contains("latest push failed"));
        record("one", true, second);
        let text = read(&config);
        assert!(text.lines().any(|line| line
            == format!(
                "off-host push one: last successful push {}",
                shown_at(Timestamp(second))
            )));
        record("one", false, 1_767_441_600_000);
        record("two", false, 1_767_441_600_000);
        let text = read(&config);
        assert!(text.lines().any(|line| line
            == format!(
                "off-host push one: last successful push {}; latest push failed",
                shown_at(Timestamp(second))
            )));
        assert!(text.contains("off-host push two: last successful push never; latest push failed"));
        assert!(!text.contains("hourly"));

        config.service.backup_push_hourly = vec!["two".into()];
        store
            .record_backup_pushed(&BackupPushed {
                destination: "two".into(),
                file: "copy".into(),
                ok: true,
                error: None,
                at: Timestamp(second),
                hourly: true,
            })
            .unwrap();
        let text = read(&config);
        let good = shown_at(Timestamp(second));
        assert!(
            text.lines().any(
                |line| line == format!("off-host push two: last successful hourly push {good}")
            )
        );
        // The hourly push does not stand in for the daily one.
        assert!(text.contains("off-host push two: last successful push never; latest push failed"));
    }
}
