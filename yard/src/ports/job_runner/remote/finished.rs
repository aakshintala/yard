//! Bounded completion notifications from a worker. Full results stay on
//! the worker: retaining review bodies here used memory for every past job.

use std::collections::{HashMap, VecDeque};

use super::super::JobState;
use crate::worker::protocol::Ended;

// A notification is two scalar fields and a key, not a result body. These
// caps leave the daemon's 150 MiB allowance for the store and live work.
const ITEMS: usize = 128;
const KEY_BYTES: usize = 4096;

#[derive(Clone, Copy)]
pub(super) struct Completion {
    pub state: JobState,
    pub tokens: Option<u64>,
}

#[derive(Default)]
pub(super) struct Finished {
    results: HashMap<String, Completion>,
    order: VecDeque<String>,
    pub generation: u64,
}

impl Finished {
    pub fn get(&self, key: &str) -> Option<&Completion> {
        self.results.get(key)
    }

    pub fn contains_key(&self, key: &str) -> bool {
        self.results.contains_key(key)
    }

    pub fn remove(&mut self, key: &str) {
        if self.results.remove(key).is_some() {
            self.order.retain(|kept| kept != key);
        }
    }

    pub fn insert(&mut self, key: &str, ended: &Ended) {
        self.generation = self.generation.wrapping_add(1);
        self.remove(key);
        if key.len() > KEY_BYTES {
            return;
        }
        if self.results.len() >= ITEMS {
            let oldest = self.order.pop_front().expect("nonempty completion cache");
            self.results.remove(&oldest);
        }
        self.order.push_back(key.to_string());
        self.results.insert(
            key.to_string(),
            Completion {
                state: ended.state,
                tokens: ended.tokens,
            },
        );
    }
}
