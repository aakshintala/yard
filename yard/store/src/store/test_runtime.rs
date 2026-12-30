//! Explicit process-wide opt-in for store fixture behavior.
//!
//! Compiling fixture APIs never changes production connections. Store unit
//! tests opt in by cfg(test); application tests opt in by constructing a
//! store fixture or fixture scratch path. Child binaries start opted out.

use std::sync::atomic::{AtomicBool, Ordering};

static ENABLED: AtomicBool = AtomicBool::new(cfg!(test));

pub(super) fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

pub(super) fn enable() {
    ENABLED.store(true, Ordering::Relaxed);
}
