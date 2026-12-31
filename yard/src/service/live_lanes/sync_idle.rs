//! Idle issue-sync gating, exercised independently of the code-host adapter.

#[derive(Default)]
pub(in crate::service) struct Idle;

impl Idle {
    /// Run a sync. The marker callback reads the store's change counter.
    pub(in crate::service) fn run<E>(&mut self, poll: bool, marker: impl FnOnce() -> Result<i64, E>, publish: impl FnOnce() -> Result<(), E>) -> Result<(), E> {
        let _ = (poll, marker()?);
        publish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    #[test]
    fn idle_sync_skips_publish_but_changes_are_seen() {
        let generation = Cell::new(0);
        let source = RefCell::new(String::new());
        let written = RefCell::new(Vec::new());
        let idle = RefCell::new(Idle);
        let sync = || idle.borrow_mut().run(false, || Ok::<_, ()>(generation.get()), || {
            written.borrow_mut().push(source.borrow().clone());
            Ok(())
        }).unwrap();
        sync();
        sync();
        assert_eq!(*written.borrow(), vec![""]);
        for change in ["ticket", "label", "post"] {
            *source.borrow_mut() = change.to_string();
            generation.set(generation.get() + 1);
            sync();
        }
        assert_eq!(*written.borrow(), vec!["", "ticket", "label", "post"]);
    }
}
