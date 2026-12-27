//! Bounded completion snapshots. Evicted results stay on the worker.

use std::collections::{HashMap, VecDeque};

mod size;
use crate::worker::protocol::Ended;

// Leave most of the daemon's 150 MiB allowance for the store and live work.
const BYTES: usize = 8 * 1024 * 1024;
const ITEMS: usize = 128;
const KEY_BYTES: usize = 4096;

#[derive(Default)]
pub(super) struct Finished {
    results: HashMap<String, (Ended, usize)>,
    bytes: usize,
    order: VecDeque<String>,
    pub generation: u64,
}

impl Finished {
    pub fn get(&self, key: &str) -> Option<&Ended> {
        self.results.get(key).map(|(ended, _)| ended)
    }

    pub fn contains_key(&self, key: &str) -> bool {
        self.results.contains_key(key)
    }

    pub fn remove(&mut self, key: &str) {
        if let Some((_, bytes)) = self.results.remove(key) {
            self.bytes -= bytes;
            self.order.retain(|kept| kept != key);
        }
    }

    pub fn insert(&mut self, key: &str, ended: &Ended) {
        self.generation = self.generation.wrapping_add(1);
        self.remove(key);
        if key.len() > KEY_BYTES {
            return;
        }
        let bytes = size::bytes(ended).saturating_add(2 * key.len());
        if bytes > BYTES {
            return;
        }
        while self.results.len() >= ITEMS || self.bytes + bytes > BYTES {
            if let Some(oldest) = self.order.front().cloned() {
                self.remove(&oldest);
            } else {
                break;
            }
        }
        self.order.push_back(key.to_string());
        self.results.insert(key.to_string(), (ended.clone(), bytes));
        self.bytes += bytes;
    }
}
