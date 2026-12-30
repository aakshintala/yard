//! `repo_hosts[]` of `GET /api/system` (repos.md section 6): each repo and
//! host with a build in the last 7 days, and what its checks and slots
//! measured. A figure with nothing to give it is null.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::ports::job_runner::slots::SlotDirSize;
use crate::store::{Pair, RepoHostBuilds, Store, StoreError};

/// One entry per repo and host. `builds` is each host's builds cap now,
/// `dirs` each host's slot directories as last read.
pub(super) fn repo_hosts(
    store: &Store,
    builds: &BTreeMap<String, u32>,
    dirs: &BTreeMap<String, Vec<SlotDirSize>>,
) -> Result<Vec<Value>, StoreError> {
    Ok(store
        .repo_host_builds(builds)?
        .iter()
        .map(|measured| entry(measured, dirs))
        .collect())
}

fn entry(measured: &RepoHostBuilds, dirs: &BTreeMap<String, Vec<SlotDirSize>>) -> Value {
    let minutes = |ms: i64| tenth(ms as f64 / 60_000.0);
    let pair_minutes = |pair: Option<Pair<i64>>| {
        pair.map_or(
            Value::Null,
            |pair| json!({"median": minutes(pair.mid), "p90": minutes(pair.high)}),
        )
    };
    let check_minutes = match (measured.check_ms, measured.base_ms) {
        (None, None) => Value::Null,
        (check, base) => json!({
            "median": check.map(|pair| minutes(pair.mid)),
            "p90": check.map(|pair| minutes(pair.high)),
            "base_median": base.map(|pair| minutes(pair.mid)),
            "base_p90": base.map(|pair| minutes(pair.high)),
        }),
    };
    // The slot time this repo's builds held, of the host's slot time in the
    // window (the cap in effect times how long it was): never over 100.
    let slot_busy_pct = (measured.open_ms > 0)
        .then(|| tenth(measured.busy_ms as f64 * 100.0 / measured.open_ms as f64));
    let gb = |mb: i64| tenth(mb as f64 / 1024.0);
    let slot_dir_gb: Vec<Value> = dirs
        .get(&measured.host)
        .into_iter()
        .flatten()
        .filter(|size| size.repo == measured.repo)
        .map(|size| json!({"dir": size.dir, "gb": size.gb}))
        .collect();
    json!({
        "repo": measured.repo,
        "host": crate::config::shown_host(&measured.host),
        "checks_per_ticket": measured.checks_per_ticket.map(|pair| {
            json!({"mean": tenth(pair.mid), "p90": tenth(pair.high)})
        }),
        "check_minutes": check_minutes,
        "slot_busy_pct": slot_busy_pct,
        "slot_wait_minutes": pair_minutes(measured.wait_ms),
        "build_peak_mem_gb": measured.peak_mem_mb.map(|pair| {
            json!({"median": gb(pair.mid), "max": gb(pair.high)})
        }),
        "slot_dir_gb": slot_dir_gb,
        "job_builds": {
            "count": measured.job_builds,
            "slot_minutes": minutes(measured.job_slot_ms),
        },
        "cache_suspect": measured.cache_suspect,
        "worktree_build_gb": measured.worktree_build_mb.map(|pair| {
            json!({"median": gb(pair.mid), "max": gb(pair.high)})
        }),
        "test_peak_mem_gb": measured.test_peak_mem_mb.map(|pair| {
            json!({"median": gb(pair.mid), "max": gb(pair.high)})
        }),
        "test_disk_gb": measured.test_disk_mb.map(|pair| {
            json!({"median": gb(pair.mid), "max": gb(pair.high)})
        }),
    })
}

/// `value` to one decimal place.
fn tenth(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY_MS: i64 = 86_400_000;

    fn measured(busy_days: i64, open_days: i64) -> RepoHostBuilds {
        RepoHostBuilds {
            repo: "example/widgets".to_string(),
            host: "h".to_string(),
            checks_per_ticket: None,
            check_ms: None,
            base_ms: None,
            held_ms: busy_days * DAY_MS,
            busy_ms: busy_days * DAY_MS,
            open_ms: open_days * DAY_MS,
            wait_ms: None,
            peak_mem_mb: None,
            job_builds: 0,
            job_slot_ms: 0,
            cache_suspect: 0,
            worktree_build_mb: None,
            test_peak_mem_mb: None,
            test_disk_mb: None,
        }
    }

    #[test]
    fn slot_busy_is_the_busy_share_of_the_slot_time_the_host_had() {
        let busy =
            |busy, open| entry(&measured(busy, open), &BTreeMap::new())["slot_busy_pct"].clone();
        assert_eq!(busy(12, 14), json!(85.7));
        assert_eq!(busy(13, 13), json!(100.0));
        assert_eq!(busy(0, 7), json!(0.0));
        assert_eq!(busy(3, 0), Value::Null);
    }
}
