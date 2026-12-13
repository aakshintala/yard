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
    // The share of the window the host's slots, as many as it has now, were
    // held by this repo's builds.
    let slot_busy_pct = builds.filter(|builds| *builds > 0).map(|builds| {
        let open = f64::from(builds) * (BUILD_DAYS * DAY_MS) as f64;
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
