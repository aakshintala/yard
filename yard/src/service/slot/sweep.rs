//! The hourly removal of slot directories over their repo's cap, on every
//! host (repos.md section 3). Edit when that sweep changes.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::{Shared, on_worker};
use crate::StoreConfig;
use crate::config::Config;
use crate::ports::clock::SystemClock;
use crate::ports::job_runner::slots;
use crate::store::{REVIEW_WORKER, Store};
use crate::worker::protocol::CacheCall;

/// How often a host's slot directories are measured against their caps: a
/// measurement walks build directories of tens of GB.
const EVERY: Duration = Duration::from_secs(60 * 60);

/// When each sweep last started and whether it is still going, by worker
/// host, and by `""` for the hosts that run in yardd.
#[derive(Default)]
pub(crate) struct CacheSweeps {
    hosts: std::sync::Mutex<HashMap<String, (Instant, bool)>>,
}

impl CacheSweeps {
    /// Whether a sweep of `host` is due; marks it going when it is.
    fn begin(&self, host: &str) -> bool {
        let mut hosts = self
            .hosts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let due = hosts
            .get(host)
            .is_none_or(|(at, going)| !going && at.elapsed() >= EVERY);
        if due {
            hosts.insert(host.to_string(), (Instant::now(), true));
        }
        due
    }

    fn end(&self, host: &str) {
        let mut hosts = self
            .hosts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((_, going)) = hosts.get_mut(host) {
            *going = false;
        }
    }
}

/// Start each due sweep of the slot directories over their cap, each on a
/// thread of its own, since it walks and deletes tens of GB.
pub(crate) fn sweep_caches(config: &Config, shared: &Arc<Shared>) {
    let caps: BTreeMap<String, u64> = config
        .repos
        .iter()
        .filter_map(|(repo, settings)| Some((repo.clone(), settings.cache_max_gb?)))
        .collect();
    if caps.is_empty() {
        return;
    }
    let workers = config
        .hosts
        .keys()
        .filter(|host| config.remote(host) && shared.workers.get(host).is_some());
    for host in std::iter::once("").chain(workers.map(String::as_str)) {
        if !shared.sweeps.begin(host) {
            continue;
        }
        let (config, shared, caps) = (config.clone(), shared.clone(), caps.clone());
        let host = host.to_string();
        std::thread::spawn(move || {
            let _cpu = shared.work.cpu_span("slot cache sweep");
            match host.is_empty() {
                true => sweep_here(&config, &caps),
                false => sweep_on_worker(&config, &shared, &host, caps),
            }
            shared.sweeps.end(&host);
        });
    }
}

/// The `(repo, slot)` of each build slot held on any of `hosts`.
fn held_slots(config: &Config, hosts: &[&str]) -> Result<Vec<(String, u32)>, String> {
    let store =
        Store::open_configured(config, Arc::new(SystemClock)).map_err(|error| error.to_string())?;
    let mut held = Vec::new();
    for host in hosts {
        let holds = store.slot_holds(host).map_err(|error| error.to_string())?;
        held.extend(holds.into_iter().map(|hold| (hold.repo, hold.slot)));
    }
    Ok(held)
}

/// The hosts that run in yardd share its worktrees, so a hold on any of them
/// keeps the slot's directory. Holds that cannot be read keep every one.
fn sweep_here(config: &Config, caps: &BTreeMap<String, u64>) {
    let hosts: Vec<&str> = config
        .hosts
        .keys()
        .map(String::as_str)
        .filter(|host| !config.remote(host))
        .chain([config.service.host.as_str(), REVIEW_WORKER])
        .collect();
    let held = |repo: &str, slot: u32| match held_slots(config, &hosts) {
        Ok(held) => held.iter().any(|(r, s)| r == repo && *s == slot),
        Err(error) => {
            eprintln!("yardd: reading the slot holds: {error}");
            true
        }
    };
    for dir in slots::sweep_over_cap(&config.worktrees, caps, &held) {
        eprintln!(
            "yardd: removed the over-cap build directory {}",
            dir.display()
        );
    }
}

fn sweep_on_worker(config: &Config, shared: &Shared, host: &str, caps: BTreeMap<String, u64>) {
    let swept = held_slots(config, &[host])
        .and_then(|held| on_worker(shared, host, CacheCall::Sweep { caps, held }));
    if let Err(error) = swept {
        eprintln!(
            "yardd: sweeping {}'s build caches: {error}",
            crate::config::shown_host(host)
        );
    }
}
