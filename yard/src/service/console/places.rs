//! The counts of what the console answers at once, each with a cap of its
//! own (t-1848; `docs/design/console-api.md`, Connections).
//!
//! Holds: The caps on connections, commands, waits and the app's requests,
//! and the place each holds while it is counted.
//!
//! Edit it for: One of those caps, or a new count. The large reads' cap is
//! in [`super::heavy`].

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Connections open at once, whatever they ask, counted as they are
/// accepted. It leaves room over the other caps together for connections
/// still sending their request, which count against nothing else.
pub(crate) const MAX_CONNECTIONS: usize = 128;
/// `/v1/command` requests answered at once. A lane waiting for a build slot
/// holds one for up to 30 seconds, so this is well over the number of lanes.
pub(crate) const MAX_COMMANDS: usize = 64;
/// The public web bundle's concurrent downloads.
pub(crate) const MAX_WEB: usize = 24;
/// Every other request answered at once, the large reads
/// ([`super::heavy::MAX_OPEN`]) apart: the app's reads and writes, sign-in,
/// files and pages.
pub(crate) const MAX_REQUESTS: usize = 16;
/// Of the commands, the `wait`s served at once. A wait holds its connection
/// for minutes; one over this cap is told to retry.
pub(crate) const MAX_WAITS: usize = 8;

/// The console's counts, all but the large reads'.
pub(crate) struct Places {
    pub(super) connections: Count,
    pub(super) commands: Count,
    pub(super) requests: Count,
    pub(super) web: Count,
    pub(super) waits: Count,
}

impl Default for Places {
    fn default() -> Places {
        Places {
            connections: Count::new(MAX_CONNECTIONS),
            commands: Count::new(MAX_COMMANDS),
            requests: Count::new(MAX_REQUESTS),
            web: Count::new(MAX_WEB),
            waits: Count::new(MAX_WAITS),
        }
    }
}

/// How many of one kind are open, and the most that may be.
pub(super) struct Count {
    open: Arc<AtomicUsize>,
    cap: usize,
}

impl Count {
    pub(super) fn new(cap: usize) -> Count {
        Count {
            open: Arc::new(AtomicUsize::new(0)),
            cap,
        }
    }

    /// Count one more until the place is dropped; `None` at once when the
    /// cap is reached.
    pub(super) fn place(&self) -> Option<Place> {
        let place = Place(self.open.clone());
        (self.open.fetch_add(1, Ordering::SeqCst) < self.cap).then_some(place)
    }

    #[cfg(test)]
    pub(super) fn open(&self) -> usize {
        self.open.load(Ordering::SeqCst)
    }
}

/// One counted connection or request, given back when dropped.
pub(super) struct Place(Arc<AtomicUsize>);

impl Drop for Place {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}
