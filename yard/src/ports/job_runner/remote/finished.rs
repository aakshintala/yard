//! A small FIFO of worker results. The worker remains the source of truth;
//! eviction changes only whether a result needs a round trip.

use std::collections::{HashMap, VecDeque};
use std::io::{self, Write};

use crate::worker::protocol::Ended;

// Leave most of the daemon's 150 MiB allowance for the store and live work.
// Both limits matter: many empty results and a few large reviews are bounded.
const ITEMS: usize = 128;
const BYTES: usize = 8 << 20;

#[derive(Default)]
pub(super) struct Finished {
    results: HashMap<String, (Ended, usize)>,
    order: VecDeque<String>,
    bytes: usize,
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

    pub fn insert(&mut self, key: String, ended: Ended) {
        self.generation = self.generation.wrapping_add(1);
        self.remove(&key);
        // Count the wire representation without allocating another copy of a
        // possibly large review. The count cap also bounds container overhead.
        let mut size = Size(key.len());
        if serde_json::to_writer(&mut size, &ended).is_err() || size.0 > BYTES {
            return;
        }
        while self.results.len() >= ITEMS || self.bytes + size.0 > BYTES {
            let oldest = self.order.pop_front().expect("nonempty result cache");
            let (_, bytes) = self.results.remove(&oldest).unwrap();
            self.bytes -= bytes;
        }
        self.bytes += size.0;
        self.order.push_back(key.clone());
        self.results.insert(key, (ended, size.0));
    }
}

struct Size(usize);

impl Write for Size {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 = self.0.saturating_add(bytes.len());
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
