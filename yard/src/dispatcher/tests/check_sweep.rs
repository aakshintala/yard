//! From its first tick, yardd removes the worktrees host checks left on a
//! host it runs in-process for tickets already closed, a batch a tick
//! (repos.md section 2, t-1065, t-1121).

use super::*;
use crate::store::ReceiptKey;

/// Notes each worktree removal, and each removal of a scratch checkout
/// alone; no pass runs. A worktree removal of a ticket in the third set
/// fails.
#[derive(Default)]
struct Removals(
    Mutex<Vec<(String, TicketId)>>,
    Mutex<Vec<(String, TicketId)>>,
    Mutex<Vec<TicketId>>,
);

impl Lanes for Removals {
    fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
        unreachable!("no pass in this test")
    }

    fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
        Ok(BaseCi::Green)
    }

    fn remove_worktree(&self, host: &str, _: &str, ticket: TicketId) -> Result<(), PortError> {
        self.0.lock().unwrap().push((host.to_string(), ticket));
        match self.2.lock().unwrap().contains(&ticket) {
            true => Err(PortError::Failed {
                port: "git",
                message: "held".to_string(),
            }),
            false => Ok(()),
        }
    }

    fn remove_scratch_checkout(
        &self,
        host: &str,
        _: &str,
        ticket: TicketId,
    ) -> Result<(), PortError> {
        self.1.lock().unwrap().push((host.to_string(), ticket));
        Ok(())
    }

    fn adopt(
        &self,
        _: TicketId,
        _: &str,
        _: &str,
        _: bool,
    ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
        unreachable!("no adoption in this test")
    }
}

#[test]
fn ended_slot_helpers_are_swept_without_activating_roles() {
    let (mut config, _dir) = config("slot-sweep-no-roles");
    config.roles = None;
    let clock: Arc<dyn Clock> = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(
        1_000_000,
    )));
    let (store, _) = crate::store::testing::as_running_activation(
        Store::open(&config.database, clock.clone()).unwrap(),
        "coordinator",
    );
    let helper = store.new_helper("model-a").unwrap();
    store
        .place_helper(helper.id, "example/widgets", "build-host")
        .unwrap();
    store
        .finish_helper(
            helper.id,
            crate::ports::job_runner::JobState::Succeeded,
            "",
            (None, &Default::default()),
            None,
        )
        .unwrap();
    let lanes = Arc::new(Removals::default());
    let mut dispatcher =
        Dispatcher::new(config, clock, lanes.clone(), Arc::new(Shared::new(1))).unwrap();
    let shared = dispatcher.shared.clone();
    let tick = shared.tick.begin(dispatcher.clock.clone());
    dispatcher.activate(&tick);
    assert_eq!(
        *lanes.1.lock().unwrap(),
        [(
            "build-host".to_string(),
            crate::activations::slot_checkout(helper.id)
        )]
    );
    assert!(store.slot_helpers_to_remove().unwrap().is_empty());
}

/// A closed ticket whose host check passed on the in-process host has its
/// worktrees there removed at the first tick, and recorded, so the next
/// start does not remove them again; an open ticket's are left alone.
#[test]
fn a_start_removes_the_check_worktrees_of_closed_tickets_on_an_in_process_host() {
    let (mut config, _dir) = config("check-sweep");
    let host = config.service.host.clone();
    assert!(!config.remote(&host));
    config
        .repos
        .get_mut("example/widgets")
        .unwrap()
        .host_checks
        .push(crate::config::HostCheck {
            name: "macos".to_string(),
            host: host.clone(),
            paths: vec![crate::config::Glob::parse("app/**").unwrap()],
            command: "true".to_string(),
            after: None,
        });
    let clock: Arc<dyn Clock> = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(
        1_000_000,
    )));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let checked = |title: &str| {
        let ticket = ticket(&store, title, &[]).id;
        let run = store.start_run(ticket, "a").unwrap();
        let job = store
            .new_job(run, ticket, crate::ports::job_runner::JobKind::Check)
            .unwrap()
            .id;
        let key = ReceiptKey {
            repo: "example/widgets".to_string(),
            tree: title.to_string(),
            command_hash: crate::store::command_hash(&["true".to_string()]),
            tools: String::new(),
            host: host.clone(),
        };
        store.write_receipt(&key, job).unwrap();
        ticket
    };
    let closed = checked("Closed");
    // An open ticket checked on the host keeps its worktrees.
    checked("Open");
    store.close_ticket(closed).unwrap();

    let lanes = Arc::new(Removals::default());
    let start = |lanes: Arc<Removals>| {
        let mut dispatcher = Dispatcher::new(
            config.clone(),
            clock.clone(),
            lanes,
            Arc::new(Shared::new(1)),
        )
        .unwrap();
        dispatcher.tick().unwrap();
        dispatcher.settle();
    };
    start(lanes.clone());
    assert_eq!(*lanes.0.lock().unwrap(), [(host.clone(), closed)]);
    let record: Vec<String> = store
        .events(closed)
        .unwrap()
        .into_iter()
        .map(|row| row.name)
        .collect();
    assert!(
        record.contains(&"after_merge.check_worktree_removed".to_string()),
        "{record:?}"
    );

    let again = Arc::new(Removals::default());
    start(again.clone());
    assert!(again.0.lock().unwrap().is_empty());
}

/// A config whose repo names a host check on the in-process host.
fn checked_config(name: &str) -> (Config, String, TempDir) {
    let (mut config, dir) = config(name);
    let host = config.service.host.clone();
    config
        .repos
        .get_mut("example/widgets")
        .unwrap()
        .host_checks
        .push(crate::config::HostCheck {
            name: "macos".to_string(),
            host: host.clone(),
            paths: vec![crate::config::Glob::parse("app/**").unwrap()],
            command: "true".to_string(),
            after: None,
        });
    (config, host, dir)
}

/// A ticket from before `host_check.worktree_made` whose host check never
/// passed has no receipt and no event, only a check job: a start still
/// removes its checkout when the repo names the host (t-1065).
#[test]
fn a_start_removes_the_check_worktree_of_an_old_closed_ticket_whose_check_left_no_receipt() {
    let (config, host, _dir) = checked_config("check-sweep-old");
    let clock: Arc<dyn Clock> = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(
        1_000_000,
    )));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let old = ticket(&store, "Old", &[]).id;
    let run = store.start_run(old, "a").unwrap();
    store
        .new_job(run, old, crate::ports::job_runner::JobKind::Check)
        .unwrap();
    store.close_ticket(old).unwrap();
    // A closed ticket that never ran a check has nothing there.
    let plain = ticket(&store, "Plain", &[]).id;
    store.close_ticket(plain).unwrap();

    let lanes = Arc::new(Removals::default());
    let mut dispatcher = Dispatcher::new(
        config.clone(),
        clock.clone(),
        lanes.clone(),
        Arc::new(Shared::new(1)),
    )
    .unwrap();
    dispatcher.tick().unwrap();
    dispatcher.settle();
    assert_eq!(*lanes.0.lock().unwrap(), [(host, old)]);
}

/// A ticket returned to the old tools closes with none of the conductor's
/// steps: its check checkout is taken at a tick, but its own worktree, kept
/// on the host it is placed on, is not (t-1065).
#[test]
fn a_tick_removes_a_returned_tickets_check_worktree_and_keeps_its_placed_worktree() {
    let (config, host, _dir) = checked_config("check-sweep-returned");
    let clock: Arc<dyn Clock> = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(
        1_000_000,
    )));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let lanes = Arc::new(Removals::default());
    let mut dispatcher = Dispatcher::new(
        config.clone(),
        clock.clone(),
        lanes.clone(),
        Arc::new(Shared::new(1)),
    )
    .unwrap();
    // Returned after the start, as the command line does.
    let made = serde_json::json!({"host": host});
    let returned = |title: &str, placed: &str| {
        let id = ticket(&store, title, &[]).id;
        store
            .append_event(id, "host_check.worktree_made", &made)
            .unwrap();
        store
            .append_event(
                id,
                crate::dispatcher::PLACED,
                &serde_json::json!({"host": placed}),
            )
            .unwrap();
        store
            .append_event(id, crate::store::TICKET_RETURNED, &serde_json::json!({}))
            .unwrap();
        store.close_ticket(id).unwrap();
        id
    };
    let elsewhere = returned("Built elsewhere", "box");
    let here = returned("Built here", &host);
    dispatcher.tick().unwrap();
    dispatcher.settle();
    assert_eq!(*lanes.0.lock().unwrap(), [(host.clone(), elsewhere)]);
    // The one placed here keeps its worktree: only its scratch checkout goes.
    assert_eq!(*lanes.1.lock().unwrap(), [(host, here)]);
}

/// Closed tickets from before the removal event, each with a check job:
/// `count` of them, in the store of `config`.
fn old_checked(store: &Store, count: usize) -> Vec<TicketId> {
    (0..count)
        .map(|n| {
            let id = ticket(store, &format!("Old {n}"), &[]).id;
            let run = store.start_run(id, "a").unwrap();
            store
                .new_job(run, id, crate::ports::job_runner::JobKind::Check)
                .unwrap();
            store.close_ticket(id).unwrap();
            id
        })
        .collect()
}

/// A start that finds many check worktrees left removes none before it
/// returns, so yardd's socket answers at once, and each tick then removes
/// at most a batch until all are gone and recorded (t-1121).
#[test]
fn a_start_with_many_check_worktrees_left_removes_them_a_batch_a_tick() {
    let (config, host, _dir) = checked_config("check-sweep-many");
    let clock: Arc<dyn Clock> = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(
        1_000_000,
    )));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let old = old_checked(&store, 2 * CHECK_SWEEP_BATCH + 5);
    let lanes = Arc::new(Removals::default());
    let mut dispatcher = Dispatcher::new(
        config.clone(),
        clock.clone(),
        lanes.clone(),
        Arc::new(Shared::new(1)),
    )
    .unwrap();
    assert!(lanes.0.lock().unwrap().is_empty());
    let removed = |count: usize| {
        let done = lanes.0.lock().unwrap();
        assert_eq!(done.len(), count);
        assert!(done.iter().all(|(on, _)| *on == host));
    };
    for count in [
        CHECK_SWEEP_BATCH,
        2 * CHECK_SWEEP_BATCH,
        old.len(),
        old.len(),
    ] {
        dispatcher.tick().unwrap();
        dispatcher.settle();
        removed(count);
    }
    let mut done: Vec<TicketId> = lanes.0.lock().unwrap().iter().map(|r| r.1).collect();
    done.sort_unstable();
    assert_eq!(done, old);
    for ticket in old {
        let names: Vec<String> = store
            .events(ticket)
            .unwrap()
            .into_iter()
            .map(|row| row.name)
            .collect();
        assert!(
            names.contains(&"after_merge.check_worktree_removed".to_string()),
            "{ticket}: {names:?}"
        );
    }
}

/// A removal that fails is not tried again while others are left, so a
/// batch of failures holds no other back; once only failures are left, the
/// sweep after that tries them again (t-1121).
#[test]
fn a_failed_check_worktree_removal_waits_until_no_other_is_left() {
    let (config, _host, _dir) = checked_config("check-sweep-failed");
    let clock: Arc<dyn Clock> = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(
        1_000_000,
    )));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let old = old_checked(&store, CHECK_SWEEP_BATCH + 3);
    let lanes = Arc::new(Removals::default());
    // The first batch all fails.
    *lanes.2.lock().unwrap() = old[..CHECK_SWEEP_BATCH].to_vec();
    let mut dispatcher = Dispatcher::new(
        config.clone(),
        clock.clone(),
        lanes.clone(),
        Arc::new(Shared::new(1)),
    )
    .unwrap();
    let tick = |dispatcher: &mut Dispatcher| {
        lanes.0.lock().unwrap().clear();
        dispatcher.tick().unwrap();
        dispatcher.settle();
        let mut tried: Vec<TicketId> = lanes.0.lock().unwrap().iter().map(|r| r.1).collect();
        tried.sort_unstable();
        tried
    };
    assert_eq!(tick(&mut dispatcher), old[..CHECK_SWEEP_BATCH]);
    // The rest go while the failures wait.
    assert_eq!(tick(&mut dispatcher), old[CHECK_SWEEP_BATCH..]);
    // Only failures left: this sweep finds none to try and frees them.
    assert!(tick(&mut dispatcher).is_empty());
    lanes.2.lock().unwrap().clear();
    assert_eq!(tick(&mut dispatcher), old[..CHECK_SWEEP_BATCH]);
    assert!(tick(&mut dispatcher).is_empty());
}

/// With nothing left to remove, looking costs the same over 500 swept closed
/// tickets as over none, and one closed after them is still found
/// (t-3478).
#[test]
fn a_sweep_with_nothing_left_does_no_work_per_closed_ticket() {
    let (config, host, _dir) = checked_config("check-sweep-cost");
    let clock: Arc<dyn Clock> = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(
        1_000_000,
    )));
    let mut store = Store::open(&config.database, clock).unwrap();
    let left = |store: &Store| {
        crate::service::hosts::check_worktrees_left_on(store, &config, &host).unwrap()
    };
    assert!(left(&store).is_empty());
    let removed = serde_json::json!({"host": host});
    for id in old_checked(&store, 500) {
        store
            .append_event(id, "after_merge.check_worktree_removed", &removed)
            .unwrap();
    }
    let work = crate::store::testing::count_work(&mut store);
    let before = work.taken().1;
    assert!(left(&store).is_empty());
    let steps = work.taken().1 - before;
    assert!(steps <= 1, "{steps}k steps with nothing left");

    let late = old_checked(&store, 1);
    assert_eq!(left(&store), late);
}
