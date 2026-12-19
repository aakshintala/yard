//! At start, yardd removes the worktrees host checks left on a host it runs
//! in-process for tickets already closed (repos.md section 2, t-1065).

use super::*;
use crate::store::ReceiptKey;

/// Notes each worktree removal, and each removal of a scratch checkout
/// alone; no pass runs.
#[derive(Default)]
struct Removals(
    Mutex<Vec<(String, TicketId)>>,
    Mutex<Vec<(String, TicketId)>>,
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
        Ok(())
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

/// A closed ticket whose host check passed on the in-process host has its
/// worktrees there removed at start, and recorded, so the next start does
/// not remove them again; an open ticket's are left alone.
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
        Dispatcher::new(
            config.clone(),
            clock.clone(),
            lanes,
            Arc::new(Shared::new(1)),
        )
        .unwrap()
    };
    drop(start(lanes.clone()));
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
    drop(start(again.clone()));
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
    drop(
        Dispatcher::new(
            config.clone(),
            clock.clone(),
            lanes.clone(),
            Arc::new(Shared::new(1)),
        )
        .unwrap(),
    );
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
