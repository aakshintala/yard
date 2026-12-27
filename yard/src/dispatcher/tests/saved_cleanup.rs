//! Saved work is kept for the full retention period and failed deletes retry.

use super::*;
use crate::ports::clock::fake::FakeClock;

#[derive(Default)]
struct Deletes(Mutex<Vec<TicketId>>);

impl Lanes for Deletes {
    fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
        unreachable!()
    }
    fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
        Ok(BaseCi::Green)
    }
    fn adopt(
        &self,
        _: TicketId,
        _: &str,
        _: &str,
        _: bool,
    ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
        unreachable!()
    }
    fn delete_closed(&self, id: TicketId) -> Result<(), ConductorError> {
        let mut calls = self.0.lock().unwrap();
        calls.push(id);
        if calls.len() == 1 {
            Err(ConductorError::Port(PortError::Failed {
                port: "git",
                message: "temporary".into(),
            }))
        } else {
            Ok(())
        }
    }
}

#[test]
fn a_due_save_is_retried_and_a_reclosed_save_keeps_its_full_time() {
    let (config, _dir) = config("saved-cleanup");
    let clock = Arc::new(FakeClock::new(Timestamp(1_000_000)));
    let deletes = Arc::new(Deletes::default());
    let mut dispatcher = Dispatcher::new(
        config,
        clock.clone(),
        deletes.clone(),
        Arc::new(Shared::new(1)),
    )
    .unwrap();
    let store = &dispatcher.store;
    let due = ticket(store, "due", &[]).id;
    let reclosed = ticket(store, "reclosed", &[]).id;
    for id in [due, reclosed] {
        store.append_event(id, "close.saved", &json!({})).unwrap();
        store.close_ticket(id).unwrap();
        store
            .append_event(
                id,
                "after_merge.done",
                &json!({"unblocked": [], "note_owed": false}),
            )
            .unwrap();
    }
    dispatcher.delete_old_saves(clock.now());
    assert!(deletes.0.lock().unwrap().is_empty());
    clock.advance(Duration::from_secs(29 * 86400));
    assert!(
        dispatcher
            .store
            .reopen_sighted(reclosed, "test", due)
            .unwrap()
    );
    dispatcher.store.close_ticket(reclosed).unwrap();
    dispatcher
        .store
        .append_event(
            reclosed,
            "after_merge.done",
            &json!({"unblocked": [], "note_owed": false}),
        )
        .unwrap();
    clock.advance(Duration::from_secs(2 * 86400));
    dispatcher.delete_old_saves(clock.now());
    assert_eq!(*deletes.0.lock().unwrap(), vec![due]);
    dispatcher.delete_old_saves(clock.now());
    assert_eq!(*deletes.0.lock().unwrap(), vec![due, due]);
    clock.advance(Duration::from_secs(28 * 86400 + 1));
    dispatcher.delete_old_saves(clock.now());
    assert_eq!(*deletes.0.lock().unwrap(), vec![due, due, reclosed]);
}

#[test]
fn a_failed_delete_does_not_remove_a_newer_save() {
    let (config, _dir) = config("saved-cleanup-reclosed-retry");
    let clock = Arc::new(FakeClock::new(Timestamp(1_000_000)));
    let deletes = Arc::new(Deletes::default());
    let mut dispatcher = Dispatcher::new(
        config,
        clock.clone(),
        deletes.clone(),
        Arc::new(Shared::new(1)),
    )
    .unwrap();
    let id = ticket(&dispatcher.store, "saved work", &[]).id;
    dispatcher
        .store
        .append_event(id, "close.saved", &json!({}))
        .unwrap();
    dispatcher.store.close_ticket(id).unwrap();
    dispatcher
        .store
        .append_event(
            id,
            "after_merge.done",
            &json!({"unblocked": [], "note_owed": false}),
        )
        .unwrap();
    clock.advance(Duration::from_secs(31 * 86400));
    dispatcher.delete_old_saves(clock.now());
    assert_eq!(*deletes.0.lock().unwrap(), vec![id]);

    assert!(dispatcher.store.reopen_sighted(id, "test", id).unwrap());
    dispatcher
        .store
        .append_event(id, "close.saved", &json!({}))
        .unwrap();
    dispatcher.store.close_ticket(id).unwrap();
    dispatcher
        .store
        .append_event(
            id,
            "after_merge.done",
            &json!({"unblocked": [], "note_owed": false}),
        )
        .unwrap();
    dispatcher.delete_old_saves(clock.now());
    assert_eq!(
        *deletes.0.lock().unwrap(),
        vec![id],
        "the newer save must not be deleted on retry"
    );

    clock.advance(Duration::from_secs(31 * 86400));
    dispatcher.delete_old_saves(clock.now());
    assert_eq!(*deletes.0.lock().unwrap(), vec![id, id]);
}
