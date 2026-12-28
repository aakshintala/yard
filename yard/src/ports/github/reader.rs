//! Which part of yard is reading a pull request, so the request record can
//! name it (`docs/design/order.md`, "Steady GitHub request budget"). Held per
//! thread: a read is made on the thread that asked for it.

use std::cell::Cell;

thread_local! {
    static READER: Cell<Option<&'static str>> = const { Cell::new(None) };
}

/// Names the thread's pull request reads until dropped.
#[must_use]
pub struct Reading(Option<&'static str>);

/// Name the reads made while the answer is held. A name already held stays:
/// the function that wanted the read, not the adapter call under it.
pub fn reading(caller: &'static str) -> Reading {
    let held = READER.get();
    READER.set(held.or(Some(caller)));
    Reading(held)
}

/// The name held now.
pub fn reader() -> Option<&'static str> {
    READER.get()
}

impl Drop for Reading {
    fn drop(&mut self) {
        READER.set(self.0);
    }
}
