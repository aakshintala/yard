//! Runs the pass over rented machines: one thread for each machine and one for
//! each service's labels, so a service that hangs holds up only its own, and
//! that only for the time `machines/bounded.rs` gives a call.
//!
//! Edit it for: how often and on which thread a machine is looked at. What a
//! look does is in `machines/pass.rs`.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use crate::StoreConfig;
use crate::config::{Config, Live};
use crate::ports::network::PrivateNetwork;
use crate::ports::rental::Rental;
use crate::service::daemon::named_thread;
use crate::service::{Lanes, Shared};
use crate::store::{Store, StoreError};
use crate::values::clock::Clock;
use crate::worker::protocol::{CacheCall, Message};

use super::bounded::{Bounded, Calls, LIMIT};
use super::pass::{Pass, PassError, SettingUp};

const EVERY: Duration = Duration::from_secs(30);
/// How often a service is asked for machines yard has no record of.
const LABELS_EVERY_MS: i64 = 24 * 60 * 60 * 1000;

type RentalFor = dyn Fn(&Config, &str) -> Option<Arc<dyn Rental>> + Send + Sync;
type NetworkFor = dyn Fn(&Config) -> Option<Arc<dyn PrivateNetwork>> + Send + Sync;

pub(crate) struct Watcher {
    pub current: Live,
    pub clock: Arc<dyn Clock>,
    pub shared: Arc<Shared>,
    pub lanes: Arc<dyn Lanes>,
    pub rental: Box<RentalFor>,
    pub network: Box<NetworkFor>,
    /// What sets a machine up; none in a test that makes no machine.
    pub setup: Option<SettingUp>,
    /// How long a look waits for one answer of a service.
    pub limit: Duration,
    calls: Calls,
    /// The looks still running, by name: none is started twice at once.
    running: Mutex<BTreeSet<String>>,
    /// When each service's labels were last found settled.
    listed: Mutex<BTreeMap<String, i64>>,
}

/// Takes a look off the running ones however it ends.
struct Running(Arc<Watcher>, String);

impl Drop for Running {
    fn drop(&mut self) {
        let mut running = self
            .0
            .running
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        running.remove(&self.1);
    }
}

impl Watcher {
    pub(crate) fn new(
        current: Live,
        clock: Arc<dyn Clock>,
        shared: Arc<Shared>,
        lanes: Arc<dyn Lanes>,
        rental: Box<RentalFor>,
        network: Box<NetworkFor>,
    ) -> Watcher {
        Watcher {
            current,
            clock,
            shared,
            lanes,
            rental,
            network,
            setup: None,
            limit: LIMIT,
            calls: Calls::default(),
            running: Mutex::default(),
            listed: Mutex::default(),
        }
    }

    pub(crate) fn run(self: Arc<Self>) {
        loop {
            if let Err(error) = self.tick() {
                eprintln!("yardd: looking at the rented machines: {error}");
            }
            std::thread::sleep(EVERY);
        }
    }

    /// Start a look at every machine and every service due one, and wait for
    /// none of them.
    pub(crate) fn tick(self: &Arc<Self>) -> Result<Vec<JoinHandle<()>>, StoreError> {
        let config = self.current.get();
        let store = Store::open_configured(&config, self.clock.clone())?;
        let mut started = Vec::new();
        for machine in store.live_rented_machines()? {
            let host = machine.host;
            started.extend(self.spawn(format!("host {host}"), move |pass| pass.look(&host)));
        }
        let now = self.clock.now().0;
        for service in config.rentals.keys().cloned() {
            let listed = self.listed.lock().unwrap_or_else(PoisonError::into_inner);
            if listed
                .get(&service)
                .is_some_and(|at| now - at < LABELS_EVERY_MS)
            {
                continue;
            }
            drop(listed);
            let watcher = self.clone();
            started.extend(self.spawn(format!("labels {service}"), move |pass| {
                if pass.find_forgotten(&service)? {
                    let mut listed = watcher
                        .listed
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    listed.insert(service, now);
                }
                Ok(())
            }));
        }
        Ok(started)
    }

    fn spawn(
        self: &Arc<Self>,
        name: String,
        look: impl FnOnce(&Pass<'_>) -> Result<(), PassError> + Send + 'static,
    ) -> Option<JoinHandle<()>> {
        let mut running = self.running.lock().unwrap_or_else(PoisonError::into_inner);
        if !running.insert(name.clone()) {
            return None;
        }
        drop(running);
        let running = Running(self.clone(), name);
        Some(named_thread("machine", move || {
            let Running(watcher, name) = &running;
            if let Err(error) = watcher.look(name, look) {
                eprintln!("yardd: the pass over {name}: {error}");
            }
        }))
    }

    fn look(
        &self,
        name: &str,
        look: impl FnOnce(&Pass<'_>) -> Result<(), PassError>,
    ) -> Result<(), PassError> {
        let config = self.current.get();
        let store = Store::open_configured(&config, self.clock.clone())?;
        look(&Pass {
            store: &store,
            config: &config,
            shared: &self.shared,
            rental: &|service| {
                Some(Arc::new(Bounded {
                    rental: (self.rental)(&config, service)?,
                    look: name.to_string(),
                    calls: self.calls.clone(),
                    limit: self.limit,
                }))
            },
            network: (self.network)(&config),
            setup: self.setup.as_ref(),
            stop_jobs: &|ticket, keys| {
                let stopped = self.lanes.stop_jobs(ticket, Some(keys), &self.shared);
                stopped.map_err(|error| error.to_string())
            },
            prepare: &|host, limit| {
                let worker = self.shared.workers.get(host);
                let worker = worker.ok_or("its worker is not connected")?;
                let call = CacheCall::Settle;
                let answer = worker.call_within("cache", limit, |id| Message::Cache { id, call });
                answer.map(|_| ()).map_err(|error| error.to_string())
            },
            now: self.clock.now().0,
        })
    }
}
