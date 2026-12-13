//! `repo_hosts[]` of `GET /api/system` (repos.md section 6): each repo and
//! host with a build in the last 7 days, and what its checks and slots
//! measured. A figure with nothing to give it is null.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::ports::job_runner::slots::SlotDirSize;
use crate::store::{BUILD_DAYS, Pair, RepoHostBuilds, Store, StoreError};

const DAY_MS: i64 = 86_400_000;

/// One entry per repo and host. `builds` is each host's build slot count,
/// `dirs` each host's slot directories as last read.
pub(super) fn repo_hosts(
    store: &Store,
    builds: &BTreeMap<String, u32>,
    dirs: &BTreeMap<String, Vec<SlotDirSize>>,
) -> Result<Vec<Value>, StoreError> {
    Ok(store
        .repo_host_builds()?
        .iter()
        .map(|measured| entry(measured, builds.get(&measured.host).copied(), dirs))
        .collect())
}

fn entry(
    measured: &RepoHostBuilds,
    builds: Option<u32>,
    dirs: &BTreeMap<String, Vec<SlotDirSize>>,
) -> Value {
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
    // The share of the window's slot time this repo's builds held. The host
    // may have had more slots than its cap now (the cap was cut), so the
    // slots are the most of the cap and the highest slot a build held in the
    // window: never fewer than the builds used, so never over 100.
    let slots = builds.unwrap_or(0).max(measured.host_slots_seen);
    let slot_busy_pct = (slots > 0).then(|| {
        let open = f64::from(slots) * (BUILD_DAYS * DAY_MS) as f64;
        tenth(measured.held_ms as f64 * 100.0 / open)
    });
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
        "host": measured.host,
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
    })
}

/// `value` to one decimal place.
fn tenth(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn measured(held_days: i64, host_slots_seen: u32) -> RepoHostBuilds {
        RepoHostBuilds {
            repo: "example/widgets".to_string(),
            host: "h".to_string(),
            checks_per_ticket: None,
            check_ms: None,
            base_ms: None,
            held_ms: held_days * DAY_MS,
            wait_ms: None,
            peak_mem_mb: None,
            job_builds: 0,
            job_slot_ms: 0,
            host_slots_seen,
        }
    }

    /// Two slots busy six days of the seven, then the cap cut to one: the
    /// share is of the two slots' time, not 171% of one.
    #[test]
    fn a_cap_cut_since_does_not_push_slot_busy_over_what_was_available() {
        let busy =
            |cap, seen| entry(&measured(12, seen), cap, &BTreeMap::new())["slot_busy_pct"].clone();
        assert_eq!(busy(Some(1), 2), json!(85.7));
        assert_eq!(busy(Some(2), 2), json!(85.7));
        assert_eq!(busy(Some(1), 1), json!(171.4));
        assert_eq!(busy(None, 0), Value::Null);
    }
}
