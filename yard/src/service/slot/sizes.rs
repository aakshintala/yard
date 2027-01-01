//! Cached measurements of host slot directories. Edit when size reporting changes.

use std::time::Duration;

use super::{Shared, call_worker};
use crate::config::Config;
use crate::ports::job_runner::slots::{self, SlotDirSize};
use crate::worker::protocol::CacheCall;

/// How long a reading of a host's slot directories is used before the next
/// `yard status` asks again.
const SIZES_FRESH: Duration = Duration::from_secs(60);

/// How long the first `yard status` of a host waits for its slot
/// directories to be read, which walks every build directory: past it, the
/// status goes without them, and the next one shows what the read found.
const SIZES_WAIT: Duration = Duration::from_millis(1500);

/// The slot directories of each host, as last read, and whether a read of
/// one is going. A read walks directories of tens of GB, and on a worker host
/// asks the worker's runner, so `yard status` never waits long for one.
#[derive(Default)]
pub(crate) struct SlotSizes {
    hosts: std::sync::Mutex<std::collections::HashMap<String, std::sync::Arc<Reading>>>,
}

#[derive(Default)]
struct Reading {
    state: std::sync::Mutex<ReadState>,
    done: std::sync::Condvar,
}

#[derive(Default)]
struct ReadState {
    dirs: Vec<SlotDirSize>,
    at: Option<std::time::Instant>,
    busy: bool,
}

/// Each slot directory on `host` and its size, as last read: from this
/// process's disk for a host that runs in it, from the worker's runner for
/// one that does not; empty for a worker that is not connected or does not
/// answer. A reading older than a minute is read again in the background.
pub(crate) fn slot_dirs(config: &Config, shared: &Shared, host: &str) -> Vec<SlotDirSize> {
    let read: Box<dyn FnOnce() -> Vec<SlotDirSize> + Send> = if config.remote(host) {
        let Some(connection) = shared.workers.get(host) else {
            return Vec::new();
        };
        let host = host.to_string();
        Box::new(move || {
            call_worker(&connection, CacheCall::SlotDirs)
                .and_then(|ok| serde_json::from_value(ok).map_err(|error| error.to_string()))
                .unwrap_or_else(|error| {
                    eprintln!("yardd: reading {host}'s slot directories: {error}");
                    Vec::new()
                })
        })
    } else {
        let worktrees = config.worktrees.clone();
        Box::new(move || slots::slot_dirs(&worktrees))
    };
    let work = shared.work.clone();
    let counted = move || {
        let _cpu = work.cpu_span("slot size read");
        read()
    };
    shared.sizes.of(host, Box::new(counted))
}

impl SlotSizes {
    fn of(
        &self,
        host: &str,
        read: Box<dyn FnOnce() -> Vec<SlotDirSize> + Send>,
    ) -> Vec<SlotDirSize> {
        let reading = self
            .hosts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entry(host.to_string())
            .or_default()
            .clone();
        let mut state = reading
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let stale = state.at.is_none_or(|at| at.elapsed() > SIZES_FRESH);
        if stale && !state.busy {
            state.busy = true;
            let again = reading.clone();
            std::thread::spawn(move || {
                let dirs = read();
                let mut state = again
                    .state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                state.dirs = dirs;
                state.at = Some(std::time::Instant::now());
                state.busy = false;
                again.done.notify_all();
            });
            // Only a read with nothing yet to show is waited for.
            if state.at.is_none() {
                let (waited, _) = reading
                    .done
                    .wait_timeout_while(state, SIZES_WAIT, |state| state.busy)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                return waited.dirs.clone();
            }
        }
        state.dirs.clone()
    }
}
