//! One store connection shared by threads that wait long: blocked requests
//! have one (t-3488), and message deliveries another (t-3530).
//!
//! Holds: [`SharedReads`]: a `yard wait` or `yard slot take` is held for as
//! long as its caller waits, and each store connection keeps its own parsed
//! copy of the schema, so such a request keeps no connection of its own. Nor
//! does a delivery that waits on a worker.
//!
//! Edit it for: What a request or a delivery uses the store through while it
//! waits.

use std::sync::{Arc, Mutex, PoisonError};

use crate::StoreConfig;
use crate::cli::Reads;
use crate::config::Config;
use crate::store::{Store, StoreError};
use crate::values::clock::Clock;

/// The connection, and the config it was opened with: a reload opens another.
#[derive(Default)]
pub(crate) struct SharedReads(Mutex<Option<(Arc<Config>, Store)>>);

impl SharedReads {
    /// Reads under `config`, one at a time. What is read or written here
    /// names no caller, and must be short: every blocked request waits its
    /// turn.
    pub(crate) fn under<'a>(&'a self, config: Arc<Config>, clock: &'a Arc<dyn Clock>) -> Under<'a> {
        Under {
            shared: self,
            config,
            clock,
        }
    }
}

/// [`SharedReads`] under one request's config.
pub(crate) struct Under<'a> {
    shared: &'a SharedReads,
    config: Arc<Config>,
    clock: &'a Arc<dyn Clock>,
}

impl Reads for Under<'_> {
    fn read<R>(&self, read: impl FnOnce(&Store) -> R) -> Result<R, StoreError> {
        let mut kept = self.shared.0.lock().unwrap_or_else(PoisonError::into_inner);
        let store = match kept.take() {
            Some((config, store)) if Arc::ptr_eq(&config, &self.config) => store,
            _ => Store::open_configured(&self.config, self.clock.clone())?,
        };
        let (_, store) = kept.insert((self.config.clone(), store));
        Ok(read(store))
    }
}
