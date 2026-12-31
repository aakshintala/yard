//! `yard status --history`.
//!
//! Holds: The text and JSON of `yardd`'s samples of itself.
//!
//! Edit it for: What the history shows.

use crate::StoreConfig;
use std::cmp::Reverse;
use std::sync::Arc;

use serde_json::{Value, json};

use crate::config::Config;
use crate::ports::clock::Clock;
use crate::store::{Store, StoreError, WorkWindow};

/// How far back `yard status --history` reads.
const HISTORY_HOURS: i64 = 24;

/// `yard status --history`: the samples `yardd` kept of itself in the last
/// [`HISTORY_HOURS`], oldest first, as `samples[]` of `{at, now_bytes,
/// peak_bytes, cpu_percent}`, each figure null when it was not read, and one
/// line each, then `work[]`, what ran in each five minutes.
pub(super) fn status_history(
    config: &Config,
    clock: &Arc<dyn Clock>,
) -> Result<(Value, String), StoreError> {
    let store = Store::open_configured(config, clock.clone())?;
    let since = crate::types::Timestamp(clock.now().0 - HISTORY_HOURS * 3_600_000);
    let samples = store.yardd_samples(since)?;
    let megabytes = |bytes: Option<u64>| match bytes {
        Some(bytes) => format!("{} MB", bytes >> 20),
        None => "-".to_string(),
    };
    let lines: Vec<String> = samples
        .iter()
        .map(|sample| {
            let cpu = match sample.cpu_percent {
                Some(percent) => format!("{percent:.1}%"),
                None => "-".to_string(),
            };
            let allocator = sample.allocator.map_or_else(String::new, |a| {
                format!(
                    "  allocator in-use {} free {} arenas {}",
                    megabytes(Some(a.in_use_bytes)),
                    megabytes(Some(a.free_bytes)),
                    a.arenas.map_or_else(|| "-".to_string(), |n| n.to_string()),
                )
            });
            format!(
                "{}  memory {} (peak {})  cpu {cpu}{allocator}",
                crate::store::format_at(sample.at),
                megabytes(sample.now_bytes),
                megabytes(sample.peak_bytes),
            )
        })
        .collect();
    let work = store.yardd_work(since)?;
    let mut lines = lines;
    lines.extend(work.iter().map(work_line));
    let value = json!({
        "work": work.iter().map(|window| json!({
            "at": window.at,
            "run_started": window.run_started,
            "kinds": window.kinds.iter().map(|(name, kind)| json!({
                "kind": name,
                "runs": kind.runs,
                "rise_bytes": kind.rise_bytes,
                "peak_rise_bytes": kind.peak_rise_bytes,
                "high_bytes": kind.high_bytes,
            })).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
        "samples": samples.iter().map(|sample| json!({
            "at": sample.at.0,
            "now_bytes": sample.now_bytes,
            "peak_bytes": sample.peak_bytes,
            "cpu_percent": sample.cpu_percent,
            "allocator": sample.allocator,
        })).collect::<Vec<_>>(),
    });
    let text = match lines.is_empty() {
        true => "no sample yet".to_string(),
        false => lines.join("\n"),
    };
    Ok((value, text))
}

/// One window's work, what grew memory most first. Megabytes are of the
/// kind's largest run, and take in what ran beside it.
fn work_line(window: &WorkWindow) -> String {
    let mut kinds: Vec<_> = window.kinds.iter().collect();
    kinds.sort_by_key(|(_, kind)| Reverse(kind.rise_bytes.max(kind.peak_rise_bytes)));
    let megabytes = |bytes: Option<u64>| bytes.map_or("-".into(), |n| (n >> 20).to_string());
    let kinds: Vec<String> = kinds
        .iter()
        .map(|(name, kind)| {
            format!(
                "{name} x{} +{} MB (peak +{}, high {})",
                kind.runs,
                megabytes(kind.rise_bytes),
                megabytes(kind.peak_rise_bytes),
                megabytes(kind.high_bytes),
            )
        })
        .collect();
    format!(
        "work {}: {}",
        crate::store::format_at(crate::types::Timestamp(window.at)),
        kinds.join("; ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::clock::fake::FakeClock;
    use crate::store::YarddSample;
    use crate::testing::TempDir;
    use crate::types::Timestamp;

    #[test]
    fn the_history_prints_the_last_day_oldest_first() {
        let dir = TempDir::new("status", "history");
        let config = Config::parse(&crate::config::testing::full("yard.db"), dir.path()).unwrap();
        let clock: Arc<dyn Clock> = Arc::new(FakeClock::new(Timestamp(2 * 86_400_000)));
        assert_eq!(status_history(&config, &clock).unwrap().1, "no sample yet");
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let sample = |at: i64, now_bytes, cpu_percent| YarddSample {
            at: Timestamp(at),
            run_started: Timestamp(0),
            now_bytes,
            peak_bytes: now_bytes,
            cpu_percent,
            allocator: now_bytes.map(|_| crate::memory::Allocator {
                in_use_bytes: 12 << 20,
                free_bytes: 72 << 20,
                arenas: Some(87),
            }),
        };
        for kept in [
            sample(86_399_999, Some(1 << 20), None),
            sample(2 * 86_400_000 - 300_000, Some(84 << 20), Some(130.5)),
            sample(2 * 86_400_000, None, None),
        ] {
            store.note_yardd_sample(&kept).unwrap();
        }
        let grown = crate::store::WorkKind {
            runs: 2,
            rise_bytes: Some(30 << 20),
            peak_rise_bytes: None,
            high_bytes: Some(90 << 20),
        };
        let window = WorkWindow {
            at: 2 * 86_400_000,
            run_started: 0,
            kinds: [("dispatcher pass".to_string(), grown)].into(),
        };
        store.save_yardd_work(&[window], 2 * 86_400_000).unwrap();
        let (value, text) = status_history(&config, &clock).unwrap();
        assert_eq!(value["work"][0]["kinds"][0]["kind"], "dispatcher pass");
        assert_eq!(value["work"][0]["kinds"][0]["peak_rise_bytes"], Value::Null);
        assert_eq!(
            text,
            "1970-01-02T23:55Z  memory 84 MB (peak 84 MB)  cpu 130.5%  allocator in-use 12 MB free 72 MB arenas 87\n\
             1970-01-03T00:00Z  memory - (peak -)  cpu -\n\
             work 1970-01-03T00:00Z: dispatcher pass x2 +30 MB (peak +-, high 90)"
        );
        assert_eq!(value["samples"][0]["cpu_percent"], 130.5);
        assert_eq!(value["samples"][1]["now_bytes"], Value::Null);
        assert_eq!(
            value["samples"][0]["allocator"],
            json!({
                "in_use_bytes": 12582912,
                "free_bytes": 75497472,
                "arenas": 87,
            })
        );
        assert_eq!(value["samples"][1]["allocator"], Value::Null);
    }
}
