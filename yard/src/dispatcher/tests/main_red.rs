//! Reading main's CI: a red main, its alerts and checks, and the tickets it
//! holds.

use super::*;
use crate::StoreConfig;

#[test]
fn a_later_blocked_main_read_does_not_hold_the_tick() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;

    struct SlowMain {
        reads: AtomicUsize,
        begun: Mutex<mpsc::Sender<()>>,
        release: Mutex<mpsc::Receiver<()>>,
    }
    impl Lanes for SlowMain {
        fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
            unreachable!()
        }
        fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
            if self.reads.fetch_add(1, Ordering::SeqCst) > 0 {
                self.begun.lock().unwrap().send(()).unwrap();
                let _ = self.release.lock().unwrap().recv();
            }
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
    }

    let (config, _dir) = config("slow-main-tick");
    let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let (release, held) = mpsc::channel();
    let (begun, begins) = mpsc::channel();
    let lanes = Arc::new(SlowMain {
        reads: AtomicUsize::new(0),
        begun: Mutex::new(begun),
        release: Mutex::new(held),
    });
    let mut dispatcher = Dispatcher::new(config, clock, lanes, Arc::new(Shared::new(1))).unwrap();
    dispatcher.tick().unwrap();
    fake.advance(Duration::from_secs(60));
    let (done, ticked) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        dispatcher.tick().unwrap();
        let _ = done.send(());
    });
    begins
        .recv_timeout(Duration::from_secs(10))
        .expect("second read did not start");
    let finished_before_release = ticked.recv_timeout(Duration::from_secs(2)).is_ok();
    drop(release);
    worker.join().unwrap();
    assert!(
        finished_before_release,
        "tick waited for the later main read"
    );
}

/// First reads overlap, but the tick cannot launch over an unread main.
#[test]
fn first_main_reads_overlap_and_hold_the_tick() {
    use std::sync::mpsc;
    struct FirstReads {
        begun: Mutex<mpsc::Sender<String>>,
        release: Arc<(Mutex<bool>, std::sync::Condvar)>,
    }
    impl Lanes for FirstReads {
        fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
            unreachable!()
        }
        fn main_ci(&self, repo: &str) -> Result<BaseCi, ConductorError> {
            self.begun.lock().unwrap().send(repo.to_string()).unwrap();
            let (lock, wake) = &*self.release;
            let mut released = lock.lock().unwrap();
            while !*released {
                released = wake.wait(released).unwrap();
            }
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
    }
    let (mut config, _dir) = config("first-main-overlap");
    config.repos.insert(
        "example/other".into(),
        config.repos.values().next().unwrap().clone(),
    );
    let clock: Arc<dyn Clock> =
        Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let (begun, begins) = mpsc::channel();
    let release = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
    let lanes = Arc::new(FirstReads {
        begun: Mutex::new(begun),
        release: release.clone(),
    });
    let mut dispatcher = Dispatcher::new(config, clock, lanes, Arc::new(Shared::new(1))).unwrap();
    let (done, ticked) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        dispatcher.tick().unwrap();
        let _ = done.send(());
    });
    let first = begins.recv_timeout(Duration::from_secs(10));
    let second = begins.recv_timeout(Duration::from_secs(2));
    let held = ticked.try_recv().is_err();
    let (lock, wake) = &*release;
    *lock.lock().unwrap() = true;
    wake.notify_all();
    worker.join().unwrap();
    assert!(
        first.is_ok() && second.is_ok(),
        "first reads did not overlap"
    );
    assert!(held, "tick did not wait for first reads");
}

/// A slow repo must not stop other repos or ready work.
#[test]
fn a_slow_main_read_does_not_stop_another_repo_or_ready_work() {
    use std::sync::mpsc;
    struct Reads {
        slow: String,
        calls: Mutex<HashMap<String, usize>>,
        begun: Mutex<mpsc::Sender<()>>,
        release: Mutex<mpsc::Receiver<()>>,
        fast_release: Mutex<mpsc::Receiver<()>>,
    }
    impl Lanes for Reads {
        fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
            Ok(Report {
                outcome: Outcome::Wait {
                    step: Step::WaitCi,
                    on: Wait::RateLimited(Duration::ZERO),
                },
                alerts: Vec::new(),
            })
        }
        fn main_ci(&self, repo: &str) -> Result<BaseCi, ConductorError> {
            let count = {
                let mut calls = self.calls.lock().unwrap();
                let count = calls.entry(repo.to_string()).or_default();
                *count += 1;
                *count
            };
            if count == 1 {
                return Ok(BaseCi::Green);
            }
            if repo == self.slow {
                self.begun.lock().unwrap().send(()).unwrap();
                let _ = self.release.lock().unwrap().recv();
            } else if count == 2 {
                let _ = self.fast_release.lock().unwrap().recv();
            }
            Ok(BaseCi::Red)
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
    }
    let (mut config, _dir) = config("slow-main-other-repo");
    let slow = config.repos.keys().next().unwrap().clone();
    let fast = "example/other".to_string();
    config
        .repos
        .insert(fast.clone(), config.repos[&slow].clone());
    let clock = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let shared = Arc::new(Shared::new(1));
    let (begun, begins) = mpsc::channel();
    let (release, held) = mpsc::channel();
    let (fast_release, fast_held) = mpsc::channel();
    let lanes = Arc::new(Reads {
        slow: slow.clone(),
        calls: Mutex::new(HashMap::new()),
        begun: Mutex::new(begun),
        release: Mutex::new(held),
        fast_release: Mutex::new(fast_held),
    });
    let mut dispatcher =
        Dispatcher::new(config, clock.clone(), lanes.clone(), shared.clone()).unwrap();
    dispatcher.tick().unwrap();
    clock.advance(Duration::from_secs(60));
    dispatcher.tick().unwrap();
    begins
        .recv_timeout(Duration::from_secs(10))
        .expect("slow read did not start");
    drop(fast_release);
    dispatcher.await_main_read(&fast);
    assert!(!shared.lock().red.contains(&fast));
    assert!(!shared.lock().red.contains(&slow));
    let ready = ticket(&store, "ready", &[]).id;
    clock.advance(Duration::from_secs(60));
    assert!(dispatcher.tick().unwrap().contains(&ready));
    assert!(shared.lock().red.contains(&fast));
    assert_eq!(
        lanes.calls.lock().unwrap()[&slow],
        2,
        "a second read started while one was in flight"
    );
    drop(release);
    dispatcher.await_main_read(&slow);
    dispatcher.tick().unwrap();
    assert!(shared.lock().red.contains(&slow));
    dispatcher.settle();
}

/// Results from old config must not colour the newly configured repo.
#[test]
fn changed_or_removed_repo_drops_the_in_flight_answer() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;
    struct BranchReads {
        calls: AtomicUsize,
        started: Mutex<mpsc::Sender<()>>,
        completed: Mutex<mpsc::Sender<()>>,
        release: Mutex<mpsc::Receiver<()>>,
    }
    impl Lanes for BranchReads {
        fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
            unreachable!()
        }
        fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
            if self.calls.fetch_add(1, Ordering::SeqCst) % 2 == 1 {
                self.started.lock().unwrap().send(()).unwrap();
                let _ = self.release.lock().unwrap().recv();
                self.completed.lock().unwrap().send(()).unwrap();
                Ok(BaseCi::Red)
            } else {
                Ok(BaseCi::Green)
            }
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
    }
    let (config, _dir) = config("main-base-changed");
    let repo = config.repos.keys().next().unwrap().clone();
    let clock = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let shared = Arc::new(Shared::new(1));
    let (started, begins) = mpsc::channel();
    let (completed, completes) = mpsc::channel();
    let (release, held) = mpsc::channel();
    let lanes = Arc::new(BranchReads {
        calls: AtomicUsize::new(0),
        started: Mutex::new(started),
        completed: Mutex::new(completed),
        release: Mutex::new(held),
    });
    let dispatcher = Dispatcher::new(config, clock.clone(), lanes.clone(), shared.clone()).unwrap();
    dispatcher.read_main();
    clock.advance(Duration::from_secs(60));
    dispatcher.read_main();
    begins.recv_timeout(Duration::from_secs(10)).unwrap();
    // A reload replaces the dispatcher's config before the next read.
    let mut dispatcher = dispatcher;
    dispatcher.config.repos.get_mut(&repo).unwrap().base_branch = "other".to_string();
    dispatcher.read_main();
    dispatcher.finish_main_read(&repo);
    assert_eq!(lanes.calls.load(Ordering::SeqCst), 3);
    release.send(()).unwrap();
    completes.recv_timeout(Duration::from_secs(10)).unwrap();
    dispatcher.read_main();
    assert!(!shared.lock().red.contains(&repo));

    // Removing and re-adding the repo makes a new first read. The old
    // answer must not turn it red, even when it finishes afterwards.
    clock.advance(Duration::from_secs(60));
    dispatcher.read_main();
    begins.recv_timeout(Duration::from_secs(10)).unwrap();
    let settings = dispatcher.config.repos.remove(&repo).unwrap();
    dispatcher.read_main();
    dispatcher.config.repos.insert(repo.clone(), settings);
    dispatcher.read_main();
    assert!(!shared.lock().red.contains(&repo));
    release.send(()).unwrap();
    completes.recv_timeout(Duration::from_secs(10)).unwrap();
    dispatcher.read_main();
    assert!(!shared.lock().red.contains(&repo));

    // Dropping the dispatcher does not join an in-flight read.
    clock.advance(Duration::from_secs(60));
    dispatcher.read_main();
    begins.recv_timeout(Duration::from_secs(10)).unwrap();
    drop(dispatcher);
    release.send(()).unwrap();
    completes.recv_timeout(Duration::from_secs(10)).unwrap();
}

/// A failed or panicking refresh cannot erase the last known colour.
#[test]
fn failed_and_panicking_main_reads_keep_the_previous_colour() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct Unreliable(AtomicUsize);
    impl Lanes for Unreliable {
        fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
            unreachable!()
        }
        fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
            match self.0.fetch_add(1, Ordering::SeqCst) {
                0 => Ok(BaseCi::Red),
                1 => Err(ConductorError::Port(PortError::Failed {
                    port: "github",
                    message: "unavailable".into(),
                })),
                2 => panic!("read failed"),
                _ => Ok(BaseCi::Green),
            }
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
    }
    let (config, _dir) = config("unreliable-main");
    let repo = config.repos.keys().next().unwrap().clone();
    let clock = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let shared = Arc::new(Shared::new(1));
    let mut dispatcher = Dispatcher::new(
        config,
        clock.clone(),
        Arc::new(Unreliable(AtomicUsize::new(0))),
        shared.clone(),
    )
    .unwrap();
    dispatcher.tick().unwrap();
    assert!(shared.lock().red.contains(&repo));
    for _ in 0..2 {
        clock.advance(Duration::from_secs(60));
        dispatcher.tick().unwrap();
        dispatcher.finish_main_reads();
        assert!(shared.lock().red.contains(&repo));
    }
    clock.advance(Duration::from_secs(60));
    dispatcher.tick().unwrap();
    dispatcher.finish_main_reads();
    assert!(!shared.lock().red.contains(&repo));

    // On a new dispatcher even a panicking first read lets the tick end,
    // and the repo is tried again when its minute is up.
    let (config, _dir) = super::config("unreliable-first-main");
    let clock = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let lanes = Arc::new(Unreliable(AtomicUsize::new(2)));
    let mut dispatcher = Dispatcher::new(
        config,
        clock.clone(),
        lanes.clone(),
        Arc::new(Shared::new(1)),
    )
    .unwrap();
    dispatcher.tick().unwrap();
    assert_eq!(lanes.0.load(Ordering::SeqCst), 3);
    clock.advance(Duration::from_secs(60));
    dispatcher.tick().unwrap();
    dispatcher.finish_main_reads();
    assert_eq!(lanes.0.load(Ordering::SeqCst), 4);
}

/// A red first answer protects merges without stopping ready work.
#[test]
fn red_first_main_holds_merges_but_launches_ready_work() {
    struct Red;
    impl Lanes for Red {
        fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
            Ok(Report {
                outcome: Outcome::Wait {
                    step: Step::WaitCi,
                    on: Wait::RateLimited(Duration::ZERO),
                },
                alerts: Vec::new(),
            })
        }
        fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
            Ok(BaseCi::Red)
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
    }
    let (config, _dir) = config("first-red-launch");
    let repo = config.repos.keys().next().unwrap().clone();
    let clock: Arc<dyn Clock> =
        Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let ready = ticket(&store, "ready", &[]).id;
    let shared = Arc::new(Shared::new(1));
    let mut dispatcher = Dispatcher::new(config, clock, Arc::new(Red), shared.clone()).unwrap();
    assert_eq!(dispatcher.tick().unwrap(), [ready]);
    assert!(shared.lock().red.contains(&repo));
    assert!(super::main_read::merge_held(&shared, &repo));
    dispatcher.settle();
}

/// Main reads as `ci` says; no pass is ever launched.
struct Main {
    ci: Mutex<BaseCi>,
    /// Reading main's failed checks fails while this is set.
    down: Mutex<bool>,
}

impl Lanes for Main {
    fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
        unreachable!("no ticket to launch")
    }

    fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
        Ok(*self.ci.lock().unwrap())
    }

    fn main_failed(&self, _: &str) -> Result<Vec<crate::ports::github::Check>, ConductorError> {
        if *self.down.lock().unwrap() {
            return Err(ConductorError::Port(crate::ports::PortError::Failed {
                port: "github",
                message: "502".to_string(),
            }));
        }
        Ok(vec![crate::ports::github::Check {
            name: "test".to_string(),
            state: crate::ports::github::CheckState::Failed,
            run: Some(crate::ports::github::RunAttempt { run: 7, attempt: 1 }),
            queued: false,
            platform: Some("macos-14".to_string()),
            conclusion: crate::ports::github::CheckState::Failed.conclusion(),
        }])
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

/// Records each repo's `sync_issues` call and whether it polled.
struct Syncing {
    calls: Mutex<Vec<(String, bool)>>,
}

impl Syncing {
    fn polls(&self) -> Vec<bool> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .map(|(_, poll)| *poll)
            .collect()
    }
}

impl Lanes for Syncing {
    fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
        unreachable!("no ticket to launch")
    }

    fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
        Ok(BaseCi::Green)
    }

    fn sync_issues(&self, repo: &str, poll: bool, _: &Shared) -> Result<(), ConductorError> {
        self.calls.lock().unwrap().push((repo.to_string(), poll));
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

/// The switch pauses launching and restarts `yardd` with the fence off
/// before its import (INSTALL.md, "The switch"): a tick while paused
/// must not poll, or the poll makes the tickets the import then skips.
#[test]
fn no_issue_is_polled_while_launching_is_paused() {
    let (config, _dir) = config("paused-poll");
    let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let lanes = Arc::new(Syncing {
        calls: Mutex::new(Vec::new()),
    });
    let shared = Arc::new(Shared::new(1));
    shared.lock().paused = true;
    let mut dispatcher =
        Dispatcher::new(config.clone(), clock, lanes.clone(), shared.clone()).unwrap();
    dispatcher.tick().unwrap();
    dispatcher.settle();
    fake.advance(Duration::from_secs(
        config.github.as_ref().unwrap().issue_poll_secs + 1,
    ));
    dispatcher.tick().unwrap();
    dispatcher.settle();
    assert_eq!(lanes.polls(), [false, false]);
    // A resume lets the first tick poll, as the first tick of a start does.
    shared.lock().paused = false;
    dispatcher.tick().unwrap();
    dispatcher.settle();
    assert_eq!(lanes.polls().last(), Some(&true));
}

/// A repo paused on its own (settings.md, "A pause for one repo") imports
/// no issue while another repo's are polled; its resume polls it.
#[test]
fn a_paused_repo_imports_no_issue_while_another_repo_does() {
    let (mut config, _dir) = config("paused-repo-poll");
    let other = config.repos.values().next().unwrap().clone();
    config.repos.insert("example/other".to_string(), other);
    let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let lanes = Arc::new(Syncing {
        calls: Mutex::new(Vec::new()),
    });
    let shared = Arc::new(Shared::new(1));
    shared.lock().paused_repos.insert(
        "example/other".to_string(),
        crate::store::Pause {
            by: "owner".to_string(),
            reason: None,
            since: Timestamp(1_000),
        },
    );
    let mut dispatcher =
        Dispatcher::new(config.clone(), clock, lanes.clone(), shared.clone()).unwrap();
    dispatcher.tick().unwrap();
    dispatcher.settle();
    let polled = |repo: &str| -> Vec<bool> {
        let calls = lanes.calls.lock().unwrap();
        calls
            .iter()
            .filter(|(on, _)| on == repo)
            .map(|(_, poll)| *poll)
            .collect()
    };
    let own = config
        .repos
        .keys()
        .find(|repo| *repo != "example/other")
        .unwrap();
    assert_eq!(polled(own), [true]);
    assert_eq!(polled("example/other"), [false]);
    shared.lock().paused_repos.clear();
    dispatcher.tick().unwrap();
    dispatcher.settle();
    assert_eq!(polled("example/other"), [false, true]);
}

/// Says when each repo's sync has begun, and holds the first repo's until
/// the test drops the other end of `release`, as a long first poll does.
struct SlowSync {
    inner: Syncing,
    slow: String,
    begun: Mutex<std::sync::mpsc::Sender<String>>,
    release: Mutex<std::sync::mpsc::Receiver<()>>,
}

impl Lanes for SlowSync {
    fn pass(&self, id: TicketId, shared: &Shared) -> Result<Report, ConductorError> {
        self.inner.pass(id, shared)
    }

    fn main_ci(&self, repo: &str) -> Result<BaseCi, ConductorError> {
        self.inner.main_ci(repo)
    }

    fn sync_issues(&self, repo: &str, poll: bool, shared: &Shared) -> Result<(), ConductorError> {
        self.inner.sync_issues(repo, poll, shared)?;
        let _ = self.begun.lock().unwrap().send(repo.to_string());
        if repo == self.slow {
            let _ = self.release.lock().unwrap().recv();
        }
        Ok(())
    }

    fn adopt(
        &self,
        id: TicketId,
        a: &str,
        b: &str,
        c: bool,
    ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
        self.inner.adopt(id, a, b, c)
    }
}

/// One repo's long sync holds neither the tick nor another repo's sync,
/// and no second sync of that repo starts while it runs.
#[test]
fn a_long_sync_of_one_repo_holds_no_tick() {
    let (mut config, _dir) = config("slow-sync");
    let other = config.repos.values().next().unwrap().clone();
    config.repos.insert("zzz/later".to_string(), other);
    let slow = config.repos.keys().next().unwrap().clone();
    let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let shared = Arc::new(Shared::new(1));
    let (release, held) = std::sync::mpsc::channel::<()>();
    let (begun, begins) = std::sync::mpsc::channel();
    let lanes = Arc::new(SlowSync {
        inner: Syncing {
            calls: Mutex::new(Vec::new()),
        },
        slow: slow.clone(),
        begun: Mutex::new(begun),
        release: Mutex::new(held),
    });
    let mut dispatcher =
        Dispatcher::new(config.clone(), clock, lanes.clone(), shared.clone()).unwrap();
    // The ticks run on a thread of their own, so one that waits on the held
    // sync fails the test instead of hanging it.
    let (tick, ticks) = std::sync::mpsc::channel::<()>();
    let (done, ticked) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        for () in ticks {
            dispatcher.tick().unwrap();
            done.send(()).unwrap();
        }
        dispatcher
    });
    let limit = Duration::from_secs(60);
    tick.send(()).unwrap();
    ticked.recv_timeout(limit).expect("a tick waited on a sync");
    let mut both = [(); 2].map(|()| begins.recv_timeout(limit).expect("a sync never began"));
    both.sort();
    assert_eq!(both, [slow.clone(), "zzz/later".to_string()]);
    fake.advance(Duration::from_secs(
        config.github.as_ref().unwrap().issue_poll_secs + 1,
    ));
    tick.send(()).unwrap();
    ticked.recv_timeout(limit).expect("a tick waited on a sync");
    // Only now does the held sync end.
    drop(release);
    drop(tick);
    worker.join().unwrap().settle();
    let calls = lanes.inner.calls.lock().unwrap();
    let slow_syncs = calls.iter().filter(|(on, _)| *on == slow).count();
    assert_eq!(slow_syncs, 1, "a second sync started beside the first");
}

/// A dispatcher over `config` whose main reads as `main` says, and the
/// state it marks red.
fn on_main(config: &Config, clock: &Arc<dyn Clock>, main: &Arc<Main>) -> (Dispatcher, Arc<Shared>) {
    let shared = Arc::new(Shared::new(1));
    let dispatcher = Dispatcher::new(config.clone(), clock.clone(), main.clone(), shared.clone());
    (dispatcher.unwrap(), shared)
}

/// Every change of a main in `store`: whether red, and when.
fn changes(store: &Store) -> Vec<(bool, i64)> {
    let all = store.main_changes_since(Timestamp(0)).unwrap();
    all.iter().map(|change| (change.red, change.at.0)).collect()
}

#[test]
fn a_red_main_is_recorded_once_and_its_record_survives_a_restart() {
    let (config, _dir) = config("red-main");
    let repo = config.repos.keys().next().unwrap().clone();
    let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let main = Arc::new(Main {
        ci: Mutex::new(BaseCi::Red),
        down: Mutex::new(false),
    });
    let (mut dispatcher, shared) = on_main(&config, &clock, &main);
    dispatcher.tick().unwrap();
    fake.advance(Duration::from_secs(1));
    dispatcher.tick().unwrap();
    assert!(shared.lock().red.contains(&repo));
    // A real shutdown waits for its backup before the next dispatcher starts.
    dispatcher.finish_backup().unwrap();
    dispatcher.settle();
    drop(dispatcher);

    // A restart forgets the red state in memory, not the record.
    let (mut dispatcher, shared) = on_main(&config, &clock, &main);
    assert!(shared.lock().red.is_empty());
    let store = Store::open(&config.database, clock.clone()).unwrap();
    assert_eq!(changes(&store), [(true, 1_000)]);
    fake.advance(Duration::from_secs(1));
    dispatcher.tick().unwrap();
    assert_eq!(changes(&store), [(true, 1_000)], "red read again");
    *main.ci.lock().unwrap() = BaseCi::Green;
    fake.advance(Duration::from_secs(60));
    dispatcher.tick().unwrap();
    dispatcher.finish_main_reads();
    assert!(shared.lock().red.is_empty());
    assert_eq!(changes(&store), [(true, 1_000), (false, 63_000)]);
    // Keep the test directory until the restarted dispatcher's backup ends.
    dispatcher.finish_backup().unwrap();
    dispatcher.settle();
}

/// parks.md P2: a red main with a ticket waiting opens `main:<repo>`,
/// naming main's failed checks; flywheel gets one alert after
/// `alert_after_minutes` and one note when main is green.
#[test]
fn a_red_main_alerts_flywheel_once_naming_its_failed_checks_and_a_note_clears_it() {
    use crate::store::{PostFilter, PostKind};

    let (config, _dir) = config("red-main-wait");
    let repo = config.repos.keys().next().unwrap().clone();
    let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let store = Store::open_configured(&config, clock.clone()).unwrap();
    let mut new = crate::store::testing::new_ticket("t", &[]);
    new.repo = repo.clone();
    let id = store.new_ticket(&new).unwrap().id;
    let main = Arc::new(Main {
        ci: Mutex::new(BaseCi::Red),
        down: Mutex::new(false),
    });
    let (mut dispatcher, shared) = on_main(&config, &clock, &main);
    // Main is red and the ticket waits on it, as a held merge does,
    // which opens the condition; the next tick names the failed checks.
    shared.lock().paused = true;
    dispatcher.tick().unwrap();
    store.condition_hold(&format!("main:{repo}"), id).unwrap();
    dispatcher.tick().unwrap();
    let open = store.open_conditions().unwrap();
    assert_eq!(open.len(), 1, "{open:?}");
    assert_eq!(open[0].name, format!("main:{repo}"));
    assert_eq!(open[0].role, "flywheel");
    assert_eq!(open[0].tickets, [id]);
    let lines = store.factory_lines(None).unwrap();
    let failed = "Failed: test (run 7 on macos-14).";
    assert!(
        lines.contains(&format!("main {repo}: red; {failed}")),
        "{lines:?}"
    );
    assert!(
        lines.contains(&format!(
            "wait main:{repo} for flywheel: 1 tickets, 0 min; {failed}"
        )),
        "{lines:?}"
    );

    let posts = |kind| {
        store
            .read_posts(&PostFilter {
                addressee: "flywheel",
                after: 0,
                kind: Some(kind),
                open_questions: false,
            })
            .unwrap()
            .into_iter()
            .map(|post| post.body)
            .collect::<Vec<_>>()
    };
    fake.advance(Duration::from_secs(29 * 60));
    dispatcher.tick().unwrap();
    dispatcher.finish_main_reads();
    assert_eq!(posts(PostKind::Alert), Vec::<String>::new());
    fake.advance(Duration::from_secs(2 * 60));
    dispatcher.tick().unwrap();
    dispatcher.finish_main_reads();
    dispatcher.tick().unwrap();
    let alerts = posts(PostKind::Alert);
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert!(alerts[0].contains(failed), "{alerts:?}");
    assert!(alerts[0].contains("1 tickets"), "{alerts:?}");

    // The alert is a topic root flywheel can reply on, resolved when main
    // goes green (console-api.md Amendment 15).
    let alert = store
        .read_posts(&PostFilter {
            addressee: "flywheel",
            after: 0,
            kind: Some(PostKind::Alert),
            open_questions: false,
        })
        .unwrap()[0]
        .id;
    *main.ci.lock().unwrap() = BaseCi::Green;
    fake.advance(Duration::from_secs(60));
    dispatcher.tick().unwrap();
    dispatcher.finish_main_reads();
    assert!(!store.topic(alert).unwrap().open);
    assert!(store.open_conditions().unwrap().is_empty());
}

/// A main that reads as `ci` says, whose failed checks are `failed`,
/// each in run 9.
pub(super) struct MainFailing {
    ci: Mutex<BaseCi>,
    failed: Mutex<Vec<&'static str>>,
}

impl MainFailing {
    pub(super) fn red(failed: Vec<&'static str>) -> MainFailing {
        MainFailing {
            ci: Mutex::new(BaseCi::Red),
            failed: Mutex::new(failed),
        }
    }
}

impl Lanes for MainFailing {
    fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
        unreachable!("no ticket to launch")
    }

    fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
        Ok(*self.ci.lock().unwrap())
    }

    fn main_finished_run(
        &self,
        repo: &str,
    ) -> Result<Vec<crate::ports::github::FinishedMainRun>, ConductorError> {
        Ok(vec![crate::ports::github::FinishedMainRun {
            commit: crate::types::CommitSha("test-commit".to_string()),
            run: Some(9),
            failed: self.main_failed(repo)?,
        }])
    }

    fn main_failed(&self, _: &str) -> Result<Vec<crate::ports::github::Check>, ConductorError> {
        Ok(self
            .failed
            .lock()
            .unwrap()
            .iter()
            .map(|name| crate::ports::github::Check {
                name: name.to_string(),
                state: crate::ports::github::CheckState::Failed,
                run: Some(crate::ports::github::RunAttempt { run: 9, attempt: 1 }),
                queued: false,
                platform: None,
                conclusion: Some("failure".to_string()),
            })
            .collect())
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

/// Tick a dispatcher over `config` with main's `failed` checks twice, a
/// minute apart, then a day later: whether main is red after each tick,
/// and the alerts flywheel got.
fn main_failing(config: &Config, failed: Vec<&'static str>) -> (Vec<bool>, Vec<String>) {
    let repo = config.repos.keys().next().unwrap().clone();
    let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let shared = Arc::new(Shared::new(1));
    let lanes = Arc::new(MainFailing::red(failed));
    main_reading(config, &fake, lanes, shared, &repo, |_, _| {})
}

/// Tick a dispatcher over `config` and `lanes` three times, a minute and
/// then a day apart, calling `between` with the lanes and the tick's
/// number before each: whether main is red after each tick, and the
/// alerts flywheel got.
fn main_reading(
    config: &Config,
    fake: &Arc<crate::ports::clock::fake::FakeClock>,
    lanes: Arc<MainFailing>,
    shared: Arc<Shared>,
    repo: &str,
    between: impl Fn(&MainFailing, usize),
) -> (Vec<bool>, Vec<String>) {
    main_reading_with(config, fake, lanes, shared, repo, None, between)
}

/// [`main_reading`] with `backup` standing in for the copy the first tick
/// starts, when given.
fn main_reading_with(
    config: &Config,
    fake: &Arc<crate::ports::clock::fake::FakeClock>,
    lanes: Arc<MainFailing>,
    shared: Arc<Shared>,
    repo: &str,
    backup: Option<backup::TestWrite>,
    between: impl Fn(&MainFailing, usize),
) -> (Vec<bool>, Vec<String>) {
    let clock: Arc<dyn Clock> = fake.clone();
    let mut dispatcher =
        Dispatcher::new(config.clone(), clock.clone(), lanes.clone(), shared.clone()).unwrap();
    dispatcher.backup_write = backup;
    let mut red = Vec::new();
    for (index, wait) in [0, 60, 24 * 60 * 60].into_iter().enumerate() {
        fake.advance(Duration::from_secs(wait));
        between(&lanes, index);
        dispatcher.tick().unwrap();
        dispatcher.finish_main_reads();
        red.push(shared.lock().red.contains(repo));
    }
    // t-1209: wait out the backup the first tick started, or the test's
    // directory can go while it still writes its `.partial`.
    dispatcher.settle();
    let store = Store::open(&config.database, clock).unwrap();
    let alerts = store
        .read_posts(&crate::store::PostFilter {
            addressee: "flywheel",
            after: 0,
            kind: Some(crate::store::PostKind::Alert),
            open_questions: false,
        })
        .unwrap();
    // The text whole: what the template's body holds, then the detail.
    let whole =
        |post: crate::store::Post| format!("{}\n{}", post.body, post.detail.unwrap_or_default());
    (red, alerts.into_iter().map(whole).collect())
}

/// `config` with its repo's `main_checks` set to `names`.
fn with_main_checks(mut config: Config, names: &[&str]) -> Config {
    for repo in config.repos.values_mut() {
        repo.main_checks = names.iter().map(|name| name.to_string()).collect();
    }
    config
}

/// repos.md section 4: a failed check outside `main_checks` does not
/// make main red; it alerts flywheel once per check name a day, naming
/// its run.
#[test]
fn a_failed_check_outside_main_checks_is_not_red_and_alerts_once_a_day() {
    let (config, _dir) = config("main-outside");
    let config = with_main_checks(config, &["test"]);
    let (red, alerts) = main_failing(&config, vec!["nightly", "nightly"]);
    assert_eq!(red, [false, false, false]);
    assert_eq!(alerts.len(), 2, "one a day: {alerts:?}");
    // The headline is cut to the template's 70 characters; the detail
    // opens with it whole.
    let head = "The check `nightly` failed on main of example/widgets on 1970-01-01, \
                but it does not make main red";
    assert_eq!(
        alerts[0].lines().next(),
        Some(crate::store::fit_template(head).as_str()),
        "the news first: {alerts:?}"
    );
    assert!(alerts[0].contains(&format!("\n{head}\n")), "{alerts:?}");
    assert!(alerts[0].contains("run 9"), "{alerts:?}");
    assert!(alerts[1].contains("1970-01-02"), "{alerts:?}");
}

/// console-api.md, "One template for every post `yardd` writes": the
/// alert's first line is at most 70 characters whatever the check's name,
/// and the detail holds the name whole.
#[test]
fn the_main_check_alert_first_line_is_bounded_for_a_long_name() {
    let (config, _dir) = config("main-outside");
    let config = with_main_checks(config, &["test"]);
    let long: &'static str = Box::leak("n".repeat(300).into_boxed_str());
    let (_, alerts) = main_failing(&config, vec![long]);
    let first = alerts[0].lines().next().unwrap();
    assert!(
        first.chars().count() <= crate::store::TEMPLATE_HEADLINE_CHARS,
        "{} characters: {first}",
        first.chars().count()
    );
    assert!(alerts[0].contains(long), "{alerts:?}");
}

/// repos.md section 4: a failed check named in `main_checks` makes main
/// red, and one outside the list beside it still alerts.
#[test]
fn a_failed_check_inside_main_checks_is_red() {
    let (config, _dir) = config("main-inside");
    let config = with_main_checks(config, &["test"]);
    let (red, alerts) = main_failing(&config, vec!["test", "nightly"]);
    assert_eq!(red, [true, true, true]);
    assert_eq!(alerts.len(), 2, "{alerts:?}");
    assert!(
        alerts.iter().all(|alert| alert.contains("`nightly`")),
        "{alerts:?}"
    );
    // Main is held here, so the alert does not say it is not.
    assert!(
        alerts
            .iter()
            .all(|alert| !alert.contains("no merge is held")),
        "{alerts:?}"
    );
}

/// Tick over `config` while main reads as each of `reads` says, in
/// order (the last again past the end), for three ticks: whether main is
/// red after each, and the alerts.
fn main_over(config: &Config, reads: Vec<(BaseCi, Vec<&'static str>)>) -> (Vec<bool>, Vec<String>) {
    let repo = config.repos.keys().next().unwrap().clone();
    let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let lanes = Arc::new(MainFailing::red(Vec::new()));
    let shared = Arc::new(Shared::new(1));
    let reads = &reads;
    main_reading(config, &fake, lanes, shared, &repo, |lanes, index| {
        let (ci, failed) = reads[index.min(reads.len() - 1)].clone();
        *lanes.ci.lock().unwrap() = ci;
        *lanes.failed.lock().unwrap() = failed;
    })
}

/// repos.md section 4: while other checks still run, a failed check
/// outside `main_checks` alerts and main is not red, and one inside it
/// is red already (a check that is running is not, #164).
#[test]
fn an_outside_failure_on_a_main_whose_checks_still_run_alerts() {
    let (config, _dir) = config("main-pending-outside");
    let config = with_main_checks(config, &["test"]);
    let (red, alerts) = main_over(&config, vec![(BaseCi::Pending, vec!["nightly"])]);
    assert_eq!(red, [false, false, false]);
    assert_eq!(alerts.len(), 2, "one a day: {alerts:?}");
    assert!(alerts[0].contains("`nightly`"), "{alerts:?}");
}

#[test]
fn a_counted_failure_on_a_main_whose_checks_still_run_is_red() {
    let (config, _dir) = config("main-pending-inside");
    let config = with_main_checks(config, &["test"]);
    let (red, alerts) = main_over(&config, vec![(BaseCi::Pending, vec!["test", "nightly"])]);
    assert_eq!(red, [true, true, true]);
    assert_eq!(alerts.len(), 2, "{alerts:?}");
}

/// A main that is red by a counted check and turns to a head whose
/// counted failure is gone, with an outside check failed and others
/// still running, is no longer red. With no failed check read it keeps
/// what it had.
#[test]
fn a_red_main_whose_only_failure_is_now_outside_is_released_while_checks_run() {
    let (config, _dir) = config("main-pending-release");
    let config = with_main_checks(config, &["test"]);
    let (red, _) = main_over(
        &config,
        vec![
            (BaseCi::Red, vec!["test"]),
            (BaseCi::Pending, Vec::new()),
            (BaseCi::Pending, vec!["nightly"]),
        ],
    );
    assert_eq!(red, [true, true, false]);
}

/// With neither list set a pending main keeps what it had, as before.
#[test]
fn with_no_repo_settings_a_pending_main_keeps_what_it_had() {
    let (config, _dir) = config("main-pending-unset");
    let (red, alerts) = main_over(
        &config,
        vec![
            (BaseCi::Red, vec!["nightly"]),
            (BaseCi::Pending, vec!["nightly"]),
            (BaseCi::Pending, Vec::new()),
        ],
    );
    assert_eq!(red, [true, true, true]);
    assert_eq!(alerts, Vec::<String>::new());
}

/// `main_checks` falls back to `required_checks`.
#[test]
fn main_checks_default_to_the_required_checks() {
    let (mut config, _dir) = config("main-required");
    for repo in config.repos.values_mut() {
        repo.required_checks = vec!["test".to_string()];
        repo.added_checks = vec![crate::config::AddedCheck {
            name: "extra".to_string(),
            decision: "D-1-1".to_string(),
        }];
    }
    let (red, _) = main_failing(&config, vec!["extra"]);
    assert_eq!(red, [true, true, true]);
    let (red, _) = main_failing(&config, vec!["nightly"]);
    assert_eq!(red, [false, false, false]);
    let (red, _) = main_failing(&config, vec!["test"]);
    assert_eq!(red, [true, true, true]);
}

/// With neither list set, any failed check on main is red, as before,
/// and none alerts as outside the list.
#[test]
fn with_no_repo_settings_a_failed_check_on_main_is_red() {
    let (config, _dir) = config("main-unset");
    let (red, alerts) = main_failing(&config, vec!["nightly"]);
    assert_eq!(red, [true, true, true]);
    assert_eq!(alerts, Vec::<String>::new());
}

/// parks.md P2: only a ticket the red main holds counts as waiting on it.
/// The one marked as main's fix is let through, so it never holds the
/// condition; one stopped by hand, with no pass to follow, lets go.
#[test]
fn a_red_main_counts_only_the_tickets_it_holds() {
    let (config, _dir) = config("red-main-holders");
    let repo = config.repos.keys().next().unwrap().clone();
    let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let ticket = |title| {
        let mut new = crate::store::testing::new_ticket(title, &[]);
        new.repo = repo.clone();
        store.new_ticket(&new).unwrap().id
    };
    let (fix, held, building) = (ticket("fix"), ticket("held"), ticket("building"));
    store
        .set_fixes_main(fix, true, "surveyor", Some("main is red"))
        .unwrap();
    let main = Arc::new(Main {
        ci: Mutex::new(BaseCi::Red),
        down: Mutex::new(false),
    });
    let (mut dispatcher, shared) = on_main(&config, &clock, &main);
    let name = format!("main:{repo}");
    // With only the fix open and nothing held, main names no waiter.
    shared.lock().paused = true;
    dispatcher.tick().unwrap();
    assert!(store.open_conditions().unwrap().is_empty());
    // A pass held by the red main, and one that is merely open.
    store.condition_hold(&name, held).unwrap();
    store.condition_hold(&name, fix).unwrap();
    dispatcher.tick().unwrap();
    let open = store.open_conditions().unwrap();
    assert_eq!(open.len(), 1, "{open:?}");
    assert_eq!(
        open[0].tickets,
        [held],
        "the fix and {building} do not wait"
    );
    // The one held is stopped by hand: nothing waits, so it closes.
    store
        .append_event(
            held,
            "parked",
            &serde_json::json!({"reason": "stopped", "step": "build", "seen": "", "logs": []}),
        )
        .unwrap();
    dispatcher.tick().unwrap();
    assert!(store.open_conditions().unwrap().is_empty());
}

/// parks.md section 1: a brief names a red main's failed checks as its
/// alert does, whether or not a ticket waits on it and a condition is open.
#[test]
fn a_red_main_with_no_waiting_ticket_still_names_its_failed_checks_in_a_brief() {
    let (config, _dir) = config("red-main-no-waiter");
    let repo = config.repos.keys().next().unwrap().clone();
    let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let main = Arc::new(Main {
        ci: Mutex::new(BaseCi::Red),
        down: Mutex::new(false),
    });
    let (mut dispatcher, _shared) = on_main(&config, &clock, &main);
    dispatcher.tick().unwrap();
    assert!(store.open_conditions().unwrap().is_empty());
    let lines = store.factory_lines(None).unwrap();
    assert!(
        lines.contains(&format!(
            "main {repo}: red; Failed: test (run 7 on macos-14)."
        )),
        "{lines:?}"
    );
    // Green again: the next minute's read sees it.
    *main.ci.lock().unwrap() = BaseCi::Green;
    fake.advance(Duration::from_secs(60));
    dispatcher.tick().unwrap();
    dispatcher.finish_main_reads();
    let lines = store.factory_lines(None).unwrap();
    assert!(lines.contains(&format!("main {repo}: green")), "{lines:?}");
}

/// parks.md section 1: a `main:<repo>` alert names the failed checks, so
/// a read that failed when the condition opened holds the one alert back
/// until a read succeeds; the alert is then posted once, with them.
#[test]
fn the_red_main_alert_waits_for_a_read_of_its_failed_checks() {
    use crate::store::{PostFilter, PostKind};

    let (config, _dir) = config("red-main-read-fails");
    let repo = config.repos.keys().next().unwrap().clone();
    let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let mut new = crate::store::testing::new_ticket("t", &[]);
    new.repo = repo.clone();
    let id = store.new_ticket(&new).unwrap().id;
    let main = Arc::new(Main {
        ci: Mutex::new(BaseCi::Red),
        down: Mutex::new(true),
    });
    let (mut dispatcher, shared) = on_main(&config, &clock, &main);
    shared.lock().paused = true;
    store.condition_hold(&format!("main:{repo}"), id).unwrap();
    let alerts = || {
        store
            .read_posts(&PostFilter {
                addressee: "flywheel",
                after: 0,
                kind: Some(PostKind::Alert),
                open_questions: false,
            })
            .unwrap()
            .into_iter()
            .map(|post| post.body)
            .collect::<Vec<_>>()
    };
    dispatcher.tick().unwrap();
    fake.advance(Duration::from_secs(31 * 60));
    dispatcher.tick().unwrap();
    dispatcher.finish_main_reads();
    dispatcher.tick().unwrap();
    assert_eq!(store.open_conditions().unwrap().len(), 1);
    assert_eq!(alerts(), Vec::<String>::new());
    // GitHub answers: the alert is posted once, naming the check.
    *main.down.lock().unwrap() = false;
    fake.advance(Duration::from_secs(60));
    dispatcher.tick().unwrap();
    dispatcher.finish_main_reads();
    dispatcher.tick().unwrap();
    let alerts = alerts();
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert!(alerts[0].contains("test (run 7 on macos-14)"), "{alerts:?}");
}

/// parks.md section 1: a `main:<repo>` holder is a ticket the red main
/// holds. One that gains an open blocker or a manual hold after main
/// refused it is refused for that reason first, so it lets go, and the
/// last to go closes the condition with no alert written.
#[test]
fn blocked_started_ticket_keeps_its_main_and_release_conditions() {
    let (config, _dir) = config("started-blocked-holder");
    let repo = config.repos.keys().next().unwrap().clone();
    let clock: Arc<dyn Clock> =
        Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let mut new = crate::store::testing::new_ticket("started", &[]);
    new.repo = repo.clone();
    let id = store.new_ticket(&new).unwrap().id;
    let blocker = store.new_ticket(&new).unwrap().id;
    store
        .append_event(id, "push.done", &serde_json::json!({"head": "abc"}))
        .unwrap();
    store.block(id, blocker).unwrap();
    for name in [format!("main:{repo}"), format!("release:{repo}")] {
        store.condition_hold(&name, id).unwrap();
    }
    let main = Arc::new(Main {
        ci: Mutex::new(BaseCi::Red),
        down: Mutex::new(false),
    });
    let (dispatcher, _) = on_main(&config, &clock, &main);
    dispatcher.release_idle_holders().unwrap();
    assert_eq!(store.conditions_held(id).unwrap().len(), 2);
}

#[test]
fn a_ticket_that_gains_a_blocker_or_a_hold_lets_go_of_the_red_main() {
    use crate::store::Hold;

    let (config, _dir) = config("red-main-blocked-holder");
    let repo = config.repos.keys().next().unwrap().clone();
    let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let ticket = |title| {
        let mut new = crate::store::testing::new_ticket(title, &[]);
        new.repo = repo.clone();
        store.new_ticket(&new).unwrap().id
    };
    let (waiting, blocked, held, blocker) = (
        ticket("waiting"),
        ticket("blocked"),
        ticket("held"),
        ticket("blocker"),
    );
    let main = Arc::new(Main {
        ci: Mutex::new(BaseCi::Red),
        down: Mutex::new(false),
    });
    let (mut dispatcher, shared) = on_main(&config, &clock, &main);
    shared.lock().paused = true;
    let name = format!("main:{repo}");
    for id in [waiting, blocked, held] {
        store.condition_hold(&name, id).unwrap();
    }
    dispatcher.tick().unwrap();
    assert_eq!(store.open_conditions().unwrap()[0].tickets.len(), 3);
    // Admission now refuses two of them for another reason.
    store.block(blocked, blocker).unwrap();
    store.hold(held, &Hold::Sighting).unwrap();
    dispatcher.tick().unwrap();
    let open = store.open_conditions().unwrap();
    assert_eq!(open.len(), 1, "{open:?}");
    assert_eq!(open[0].tickets, [waiting]);
    // The last one blocked too: nothing waits, so nothing stays open.
    store.block(waiting, blocker).unwrap();
    dispatcher.tick().unwrap();
    assert!(store.open_conditions().unwrap().is_empty());
}

/// parks.md P2: the console stopping the only ticket that waits on a CI
/// wait leaves no pass to release it, so the dispatcher's sweep does: the
/// condition closes, with its note when it had alerted.
#[test]
fn a_ticket_stopped_by_hand_lets_go_of_the_ci_condition_it_held() {
    use crate::store::{PostFilter, PostKind};

    let (config, _dir) = config("stopped-ci-holder");
    let repo = config.repos.keys().next().unwrap().clone();
    let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let store = Store::open(&config.database, clock.clone())
        .unwrap()
        .with_routing(crate::store::testing::team());
    let mut new = crate::store::testing::new_ticket("t", &[]);
    new.repo = repo.clone();
    let id = store.new_ticket(&new).unwrap().id;
    let name = format!("ci:{repo}");
    store.condition_hold(&name, id).unwrap();
    assert!(store.condition_alert(&name, 0, Some("stuck")).unwrap());
    let main = Arc::new(Main {
        ci: Mutex::new(BaseCi::Green),
        down: Mutex::new(false),
    });
    let (mut dispatcher, shared) = on_main(&config, &clock, &main);
    shared.lock().paused = true;
    // A ticket that is only waiting keeps it.
    dispatcher.tick().unwrap();
    assert_eq!(store.open_conditions().unwrap().len(), 1);
    // Stopped by hand: no pass follows, and the next tick lets go.
    store
        .append_event(
            id,
            "parked",
            &serde_json::json!({"reason": "stopped", "step": "build", "seen": "", "logs": []}),
        )
        .unwrap();
    dispatcher.tick().unwrap();
    assert!(store.open_conditions().unwrap().is_empty());
    let alerts = store
        .read_posts(&PostFilter {
            // This store has no config's routing: the repo's role is its
            // triage role.
            addressee: "surveyor",
            after: 0,
            kind: Some(PostKind::Alert),
            open_questions: false,
        })
        .unwrap();
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert!(!store.topic(alerts[0].id).unwrap().open);
}

#[test]
fn a_pending_main_keeps_the_state_it_had_and_records_nothing() {
    let (config, _dir) = config("pending-main");
    let repo = config.repos.keys().next().unwrap().clone();
    let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let main = Arc::new(Main {
        ci: Mutex::new(BaseCi::Pending),
        down: Mutex::new(false),
    });
    let set = |ci| *main.ci.lock().unwrap() = ci;
    let (mut dispatcher, shared) = on_main(&config, &clock, &main);
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let red = || shared.lock().red.contains(&repo);

    // Green on first sight.
    dispatcher.tick().unwrap();
    assert!(!red());
    assert_eq!(changes(&store), []);

    // A finished failure turns it red; pending after it stays red.
    set(BaseCi::Red);
    fake.advance(Duration::from_secs(60));
    dispatcher.tick().unwrap();
    dispatcher.finish_main_reads();
    set(BaseCi::Pending);
    fake.advance(Duration::from_secs(60));
    dispatcher.tick().unwrap();
    dispatcher.finish_main_reads();
    assert!(red());
    assert_eq!(changes(&store), [(true, 61_000)]);

    // An all-passed commit turns it green; pending after it stays green.
    set(BaseCi::Green);
    fake.advance(Duration::from_secs(60));
    dispatcher.tick().unwrap();
    dispatcher.finish_main_reads();
    set(BaseCi::Pending);
    fake.advance(Duration::from_secs(60));
    dispatcher.tick().unwrap();
    assert!(!red());
    assert_eq!(changes(&store), [(true, 61_000), (false, 181_000)]);
}

#[test]
fn a_failed_red_main_close_is_retried_with_the_count_of_held_merges() {
    let (config, _dir) = config("red-main-retry");
    let repo = config.repos.keys().next().unwrap().clone();
    let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let root = store
        .new_post(&crate::store::NewPost {
            sender: "yardd".to_string(),
            addressee: Some("owner".to_string()),
            kind: crate::store::PostKind::Alert,
            ticket: None,
            reply_to: None,
            body: crate::store::red_main_title(&repo),
        })
        .unwrap()
        .id;
    let main = Arc::new(Main {
        ci: Mutex::new(BaseCi::Red),
        down: Mutex::new(false),
    });
    let (mut dispatcher, shared) = on_main(&config, &clock, &main);
    dispatcher.tick().unwrap();
    for pr in [1, 2] {
        shared
            .lock()
            .held
            .entry(repo.clone())
            .or_default()
            .insert(crate::types::PrNumber(pr));
    }

    // The close fails once: a trigger refuses the thread's green post.
    let other = rusqlite::Connection::open(&config.database).unwrap();
    other
        .execute_batch(
            "CREATE TRIGGER no_green BEFORE INSERT ON posts
                 WHEN NEW.body LIKE 'Main is green%'
                 BEGIN SELECT RAISE(ABORT, 'refused'); END;",
        )
        .unwrap();
    *main.ci.lock().unwrap() = BaseCi::Green;
    fake.advance(Duration::from_secs(60));
    dispatcher.tick().unwrap();
    dispatcher.finish_main_reads();
    assert!(store.topic(root).unwrap().open);

    other.execute_batch("DROP TRIGGER no_green;").unwrap();
    fake.advance(Duration::from_secs(1));
    dispatcher.tick().unwrap();
    let topic = store.topic(root).unwrap();
    assert!(!topic.open);
    assert_eq!(
        topic.replies[0].body,
        "Main is green again; 2 merges were held"
    );
    assert!(shared.lock().held.is_empty());
}

#[test]
fn the_green_report_counts_each_ticket_that_waited_on_main_not_only_held_merges() {
    let (config, _dir) = config("red-main-waiters");
    let repo = config.repos.keys().next().unwrap().clone();
    let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let root = store
        .new_post(&crate::store::NewPost {
            sender: "yardd".to_string(),
            addressee: Some("owner".to_string()),
            kind: crate::store::PostKind::Alert,
            ticket: None,
            reply_to: None,
            body: crate::store::red_main_title(&repo),
        })
        .unwrap()
        .id;
    let main = Arc::new(Main {
        ci: Mutex::new(BaseCi::Red),
        down: Mutex::new(false),
    });
    let (mut dispatcher, shared) = on_main(&config, &clock, &main);
    shared.lock().paused = true;
    // One head waits on what fails on main (no merge was held), and the
    // conductor holds `main:<repo>` for it.
    let mut new = crate::store::testing::new_ticket("waits", &[]);
    new.repo = repo.clone();
    let waiting = store.new_ticket(&new).unwrap().id;
    store
        .condition_hold(&format!("main:{repo}"), waiting)
        .unwrap();
    dispatcher.tick().unwrap();
    assert!(shared.lock().held.is_empty());

    *main.ci.lock().unwrap() = BaseCi::Green;
    fake.advance(Duration::from_secs(60));
    dispatcher.tick().unwrap();
    dispatcher.finish_main_reads();
    let topic = store.topic(root).unwrap();
    assert!(!topic.open);
    assert_eq!(
        topic.replies[0].body,
        "Main is green again; 1 merges were held"
    );
}

/// Release runs that fail to read while `down` is set, and list none after.
struct Releases {
    down: Mutex<bool>,
}

impl Lanes for Releases {
    fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
        unreachable!("no ticket to launch")
    }

    fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
        Ok(BaseCi::Green)
    }

    fn workflow_runs(
        &self,
        _: &str,
        _: &str,
        _: &str,
    ) -> Result<Vec<crate::ports::github::WorkflowRun>, ConductorError> {
        match *self.down.lock().unwrap() {
            true => Err(ConductorError::Port(crate::ports::PortError::Failed {
                port: "github",
                message: "no answer".to_string(),
            })),
            false => Ok(Vec::new()),
        }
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
fn disabling_access_only_holds_merges_until_release_read_succeeds() {
    use crate::ports::github::{GitHub, OpenPr, ReviewStatus, Squash, fake::FakeCodeHost};
    use crate::types::CommitSha;

    let (mut config, _dir) = config("access-only-release-reload");
    let repo = "example/widgets";
    let settings = config.repos.get_mut(repo).unwrap();
    settings.access_only = true;
    settings.release_hold = Some(crate::config::ReleaseHold {
        workflow: "release.yml".into(),
        events: vec!["schedule".into()],
        jobs: Vec::new(),
    });
    let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let live = crate::config::Live::from(config.clone());
    let lanes = Arc::new(Releases {
        down: Mutex::new(true),
    });
    let shared = Arc::new(Shared::new(1));
    let mut dispatcher = Dispatcher::new(&live, clock, lanes.clone(), shared.clone()).unwrap();
    dispatcher.tick().unwrap();
    assert!(!shared.lock().release_held(repo));

    config.repos.get_mut(repo).unwrap().access_only = false;
    live.replace(config.clone(), toml::Table::new());
    dispatcher.take_config().unwrap();
    let github = FakeCodeHost::new();
    let hold = crate::service::hold::HoldMerges {
        code_host: &github,
        shared: &shared,
        wait: Duration::from_secs(60),
        pass: None,
        red_main_holds: &|_| true,
    };
    let head = CommitSha("c1".into());
    let pr = hold
        .open_pr(&OpenPr {
            draft: false,
            labels: Vec::new(),
            repo: repo.into(),
            branch: "yard/t-1".into(),
            head: head.clone(),
            title: "t".into(),
            body: String::new(),
        })
        .unwrap();
    hold.post_status(repo, &head, ReviewStatus::Approved)
        .unwrap();
    let assert_held = || {
        assert!(matches!(
            hold.merge(repo, pr, &head, &Squash::default()),
            Err(crate::ports::PortError::RateLimited {
                held_by: crate::ports::HeldBy::ReleaseRed,
                ..
            })
        ))
    };
    assert_held();
    dispatcher.tick().unwrap();
    assert_held();

    *lanes.down.lock().unwrap() = false;
    fake.advance(Duration::from_secs(6 * 60));
    dispatcher.tick().unwrap();
    live.replace(config, toml::Table::new());
    dispatcher.take_config().unwrap();
    assert!(hold.merge(repo, pr, &head, &Squash::default()).is_ok());
}

/// t-904: one unanswered GitHub read opens `github` and `github:<repo>`; a
/// later answered read, even after `yardd` restarted, closes them.
#[test]
fn a_github_condition_opened_by_one_unanswered_read_closes_when_a_read_answers() {
    let (mut config, _dir) = config("github-closes");
    let repo = config.repos.keys().next().unwrap().clone();
    config.repos.get_mut(&repo).unwrap().release_hold = Some(crate::config::ReleaseHold {
        workflow: "release.yml".to_string(),
        events: vec!["schedule".to_string()],
        jobs: Vec::new(),
    });
    let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let lanes = Arc::new(Releases {
        down: Mutex::new(true),
    });
    let new = || {
        Dispatcher::new(
            config.clone(),
            clock.clone(),
            lanes.clone(),
            Arc::new(Shared::new(1)),
        )
        .unwrap()
    };
    let mut dispatcher = new();
    dispatcher.tick().unwrap();
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let open = |store: &Store| -> Vec<String> {
        let mut names: Vec<String> = store
            .open_conditions()
            .unwrap()
            .into_iter()
            .map(|open| open.name)
            .filter(|name| name.starts_with("github"))
            .collect();
        names.sort();
        names
    };
    assert_eq!(open(&store), ["github", format!("github:{repo}").as_str()]);
    // GitHub answers again; yardd restarted in between.
    drop(dispatcher);
    *lanes.down.lock().unwrap() = false;
    fake.advance(Duration::from_secs(6 * 60));
    let mut dispatcher = new();
    dispatcher.tick().unwrap();
    assert_eq!(
        open(&store),
        Vec::<String>::new(),
        "still open after an answered read"
    );
    // The threshold passes with GitHub answering: no alert.
    fake.advance(Duration::from_secs(40 * 60));
    dispatcher.tick().unwrap();
    assert_eq!(open(&store), Vec::<String>::new());
    assert_eq!(github_alerts(&store), Vec::<String>::new());
}

fn github_alerts(store: &Store) -> Vec<String> {
    use crate::store::{PostFilter, PostKind};
    ["flywheel", "switchyard", "owner"]
        .into_iter()
        .flat_map(|role| {
            store
                .read_posts(&PostFilter {
                    addressee: role,
                    after: 0,
                    kind: Some(PostKind::Alert),
                    open_questions: false,
                })
                .unwrap()
        })
        .map(|post| post.body)
        .filter(|body| body.contains("GitHub"))
        .collect()
}

/// t-904: a ticket holding `github` whose wait is no longer on GitHub (its
/// pass ended another way) is released by the sweep, which closes the
/// condition; no alert follows at the threshold.
#[test]
fn a_github_condition_held_by_a_ticket_no_longer_waiting_on_github_closes() {
    let (config, _dir) = config("github-holder-gone");
    let repo = config.repos.keys().next().unwrap().clone();
    let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let mut new = crate::store::testing::new_ticket("t", &[]);
    new.repo = repo.clone();
    let id = store.new_ticket(&new).unwrap().id;
    let main = Arc::new(Main {
        ci: Mutex::new(BaseCi::Green),
        down: Mutex::new(false),
    });
    let (mut dispatcher, shared) = on_main(&config, &clock, &main);
    shared.lock().paused = true;
    for name in ["github".to_string(), format!("github:{repo}")] {
        store.condition_hold(&name, id).unwrap();
        store.condition_alert(&name, 30, None).unwrap();
    }
    dispatcher.tick().unwrap();
    let open = store.open_conditions().unwrap();
    assert!(
        open.iter().all(|open| !open.name.starts_with("github")),
        "{open:?}"
    );
    fake.advance(Duration::from_secs(40 * 60));
    dispatcher.tick().unwrap();
    assert_eq!(github_alerts(&store), Vec::<String>::new());
}

#[test]
fn cached_main_answer_does_not_close_a_new_github_outage() {
    let (config, _dir) = config("github-cached-main-answer");
    let repo = config.repos.keys().next().unwrap().clone();
    let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let main = Arc::new(Main {
        ci: Mutex::new(BaseCi::Green),
        down: Mutex::new(false),
    });
    let (dispatcher, _) = on_main(&config, &clock, &main);
    dispatcher.read_main();
    for name in ["github".to_string(), format!("github:{repo}")] {
        store.condition_open(&name, None).unwrap();
    }
    dispatcher.read_main();
    assert_eq!(
        store
            .open_conditions()
            .unwrap()
            .iter()
            .filter(|c| c.name.starts_with("github"))
            .count(),
        2
    );
    fake.advance(Duration::from_secs(60));
    dispatcher.read_main();
    dispatcher.finish_main_reads();
    assert!(
        store
            .open_conditions()
            .unwrap()
            .iter()
            .all(|c| !c.name.starts_with("github"))
    );
}

/// t-904: a holderless `github` condition of a repo with no `release_hold`
/// closes when an ordinary read of main answers; no alert follows.
#[test]
fn an_answered_read_of_main_closes_a_holderless_github_condition() {
    let (config, _dir) = config("github-main-answers");
    let repo = config.repos.keys().next().unwrap().clone();
    let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let store = Store::open(&config.database, clock.clone()).unwrap();
    for name in ["github".to_string(), format!("github:{repo}")] {
        store.condition_open(&name, None).unwrap();
        store.condition_alert(&name, 30, None).unwrap();
    }
    let main = Arc::new(Main {
        ci: Mutex::new(BaseCi::Green),
        down: Mutex::new(false),
    });
    let (mut dispatcher, shared) = on_main(&config, &clock, &main);
    shared.lock().paused = true;
    dispatcher.tick().unwrap();
    let open = store.open_conditions().unwrap();
    assert!(
        open.iter().all(|open| !open.name.starts_with("github")),
        "{open:?}"
    );
    fake.advance(Duration::from_secs(40 * 60));
    dispatcher.tick().unwrap();
    assert_eq!(github_alerts(&store), Vec::<String>::new());
}

/// t-1209: `main_reading` returns only once the backup its first tick
/// started has ended. The backup here is held in flight until the test lets
/// it go: a helper that returned first would leave it writing in a
/// directory the test is about to delete.
#[test]
fn main_reading_waits_for_the_backup_it_started() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let (config, _dir) = config("main-waits-for-backup");
    let repo = config.repos.keys().next().unwrap().clone();
    let (started_tx, started) = std::sync::mpsc::channel::<()>();
    let (release, wait) = std::sync::mpsc::channel::<()>();
    let (started_tx, wait) = (Mutex::new(started_tx), Mutex::new(wait));
    let ended = Arc::new(AtomicBool::new(false));
    let end = ended.clone();
    let path = config.service.backup_dir.join("yard-1.db.zst");
    let write: backup::TestWrite = Arc::new(move |_: &backup::Copier, _: Timestamp| {
        started_tx.lock().unwrap().send(()).unwrap();
        // Bounded, so a test that never releases fails and does not hang.
        let released = wait.lock().unwrap().recv_timeout(Duration::from_secs(30));
        end.store(true, Ordering::SeqCst);
        released
            .map(|()| backup::Written {
                path: path.clone(),
                used: Default::default(),
                already_missing: Default::default(),
            })
            .map_err(|_| DispatchError::Backup {
                path: path.clone(),
                source: std::io::Error::other("never released"),
            })
    });
    // Sent as the helper starts its last tick, so the test knows the helper
    // is past the first two and has only that tick and its end left.
    let (last_tx, last) = std::sync::mpsc::channel::<()>();
    let last_tx = Mutex::new(last_tx);
    let reading = {
        let config = config.clone();
        std::thread::spawn(move || {
            let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
            let lanes = Arc::new(MainFailing::red(vec!["nightly"]));
            main_reading_with(
                &config,
                &fake,
                lanes,
                Arc::new(Shared::new(1)),
                &repo,
                Some(write),
                |_, index| {
                    if index == 2 {
                        last_tx.lock().unwrap().send(()).unwrap();
                    }
                },
            )
        })
    };
    started.recv_timeout(Duration::from_secs(30)).unwrap();
    last.recv_timeout(Duration::from_secs(30)).unwrap();
    // The helper has one tick left, which takes milliseconds: given up to
    // 2 s it returns well within them unless it waits for the backup, which
    // only this test lets go. It is polled, not slept on, so a delayed
    // thread is waited for and the test ends as soon as the helper does.
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while !reading.is_finished() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    let returned_early = reading.is_finished();
    release.send(()).unwrap();
    reading.join().unwrap();
    assert!(
        !returned_early,
        "main_reading returned with a backup running"
    );
    assert!(
        ended.load(Ordering::SeqCst),
        "main_reading returned before the backup ended"
    );
}
