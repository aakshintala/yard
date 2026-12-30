//! Identities 22: the worker rotates its issued token with fewer than seven
//! days left, and recovers from a rotate cut short at any step.

use crate::StoreConfig;
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::AtomicUsize;

use super::*;
use crate::ports::job_runner::remote::Connection;
use crate::service::actor::hash;
use crate::store::{NewToken, Revoke};

const DAY: i64 = 24 * 60 * 60 * 1000;
const OLD: &str = "yard_worker_lane-host-old-token-for-rotate-tests";
const NEXT: &str = "yard_worker_lane-host-next-token-for-rotate-tests";

/// A listener, a store and a worker whose `token_file` holds `OLD`, issued
/// to `worker:lane-host` with `days` left.
struct Rig {
    dir: TempDir,
    config: Config,
    shared: Arc<Shared>,
    worker: Arc<Worker>,
    calls: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
}

fn store(config: &Config) -> Store {
    Store::open_configured(config, Arc::new(SystemClock)).unwrap()
}

fn new_token(token: &str, days: i64, now: i64) -> NewToken {
    NewToken {
        identity: "worker:lane-host".to_string(),
        hash: hash(token),
        scope: serde_json::json!({}),
        bind_uid: None,
        ticket: None,
        claim_gen: None,
        expires_at: Some(crate::types::Timestamp(now + days * DAY)),
    }
}

/// `token`'s row id.
fn id_of(config: &Config, token: &str) -> i64 {
    store(config)
        .token_by_hash(&hash(token))
        .unwrap()
        .unwrap()
        .id
}

/// Rotate `old` in the store as `yard token rotate` does, the new token
/// with `days` left.
fn rotate_in_store(config: &Config, old: &str, new: &str, days: i64) -> Result<(), String> {
    let store = store(config);
    let row = store
        .token_by_hash(&hash(old))
        .map_err(|e| e.to_string())?
        .ok_or("no such token")?;
    let now = store.now().0;
    store
        .rotate_token(row.id, &new_token(new, days, now), &row.identity)
        .map_err(|e| e.to_string())?
        .ok_or("the old token is revoked")?;
    Ok(())
}

impl Rig {
    /// A rig whose failed rotates are tried again after 10 ms, doubling
    /// to 200.
    fn new(name: &str, days: i64) -> Rig {
        Rig::with_backoff(
            name,
            days,
            Duration::from_millis(10),
            Duration::from_millis(200),
        )
    }

    /// A rig whose failed rotates pause `min`, doubling to `max`.
    fn with_backoff(name: &str, days: i64, min: Duration, max: Duration) -> Rig {
        let dir = temp_dir(name);
        let shared = Arc::new(Shared::new(1));
        let (config, addr) = listen(&dir, shared.clone());
        let now = store(&config).now().0;
        store(&config)
            .issue_token(&new_token(OLD, days, now), "admin")
            .unwrap();
        let mut worker = Worker::new(worker_config(&dir, &addr, OLD)).unwrap();
        worker.heartbeat = Duration::from_millis(50);
        worker.backoff_min = min;
        worker.rotate_pause = min;
        worker.backoff_max = max;
        let calls = Arc::new(AtomicUsize::new(0));
        let (counted, yard) = (calls.clone(), config.clone());
        // Each rotate's token has 30 days: it is not rotated again.
        *worker.rotate_with.lock().unwrap() = Some(Box::new(move |old| {
            let n = counted.fetch_add(1, Ordering::SeqCst);
            let new = format!("{NEXT}-{n}");
            rotate_in_store(&yard, old, &new, 30)?;
            Ok(new)
        }));
        Rig {
            dir,
            config,
            shared,
            worker: Arc::new(worker),
            calls,
            stop: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Connect, and connect again whenever the connection ends, until the
    /// rig drops: the loop [`Worker::run`] keeps, without its pauses.
    fn serve(&self) {
        let (worker, stop) = (self.worker.clone(), self.stop.clone());
        std::thread::spawn(move || {
            while !stop.load(Ordering::SeqCst) {
                let _ = worker.connect_once();
                std::thread::sleep(Duration::from_millis(20));
            }
        });
    }

    fn token_file(&self) -> PathBuf {
        self.dir.join("worker.token")
    }

    fn next_file(&self) -> PathBuf {
        rotate::next_path(&self.token_file())
    }

    fn file(&self) -> Option<String> {
        rotate::read_token(&self.token_file())
    }

    /// The worker registered with `token`, which `token_file` alone holds,
    /// and no rotate is under way: one the register began on its own thread
    /// has ended, and the register after it was answered.
    fn settled_on(&self, token: &str) {
        wait_until("the worker to register with one token file", || {
            let rotation = self.worker.rotation.lock().unwrap();
            self.worker.live.load(Ordering::SeqCst) != 0
                && !rotation.busy
                && !rotation.registering
                && self.worker.token() == token
                && self.file().as_deref() == Some(token)
                && !self.next_file().exists()
        });
    }

    fn live(&self, token: &str) -> bool {
        let store = store(&self.config);
        let now = store.now();
        store
            .token_by_hash(&hash(token))
            .unwrap()
            .is_some_and(|row| row.live(now))
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.worker.hang_up(self.worker.live.load(Ordering::SeqCst));
    }
}

/// With fewer than seven days left the worker rotates after it registers:
/// the register after carries the new token, is accepted and revokes the
/// old; the new file alone remains, and the processes it starts never had
/// the `.next` token.
#[test]
fn a_worker_with_under_seven_days_rotates_and_registers_with_the_new_token() {
    let rig = Rig::new("rotate", 3);
    rig.serve();
    let new = format!("{NEXT}-0");
    rig.settled_on(&new);
    assert!(!rig.live(OLD), "the new token's register revokes the old");
    assert!(rig.live(&new));
    assert_eq!(rig.calls.load(Ordering::SeqCst), 1);
    // The token files settle before the register with the new token puts
    // the connection back in the table: wait for it there.
    wait_until("the new token's connection in the table", || {
        rig.shared
            .workers
            .get("lane-host")
            .is_some_and(|connection| connection.alive())
    });
}

/// A rotated token that has under seven days too is not rotated again
/// within a day.
#[test]
fn a_worker_rotates_once_and_not_again_within_a_day() {
    let rig = Rig::new("rotate-once", 3);
    let (counted, yard) = (rig.calls.clone(), rig.config.clone());
    *rig.worker.rotate_with.lock().unwrap() = Some(Box::new(move |old| {
        let n = counted.fetch_add(1, Ordering::SeqCst);
        let new = format!("{NEXT}-{n}");
        rotate_in_store(&yard, old, &new, 3)?;
        Ok(new)
    }));
    rig.serve();
    rig.settled_on(&format!("{NEXT}-0"));
    // Each heartbeat ack carries the expiry, which is under seven days: three
    // more are taken in, and none begins another rotate.
    let taken = rig.worker.acks_taken.load(Ordering::SeqCst);
    wait_until("three more heartbeat acks", || {
        rig.worker.acks_taken.load(Ordering::SeqCst) >= taken + 3
    });
    assert_eq!(rig.worker.rotates_begun.load(Ordering::SeqCst), 1);
    assert_eq!(rig.calls.load(Ordering::SeqCst), 1);
}

/// Between a rotate's hang-up and the register with its token, an ack that
/// is still being read (a heartbeat ack buffered on the old connection) must
/// not begin a second rotate.
#[test]
fn an_ack_between_a_rotate_and_its_register_does_not_begin_another() {
    let rig = Rig::new("rotate-window", 3);
    let soon = i64::try_from(epoch_ms(SystemTime::now())).unwrap() + DAY;
    rig.worker.consider_rotate(0, soon);
    wait_until("the rotate to end", || {
        rig.worker.rotates_begun.load(Ordering::SeqCst) == 1
            && !rig.worker.rotation.lock().unwrap().busy
    });
    // The register with the new token has not happened yet.
    rig.worker.consider_rotate(0, soon);
    assert_eq!(rig.worker.rotates_begun.load(Ordering::SeqCst), 1);
}

/// A rotate that fails is tried again within the day: here yardd's answer
/// is lost once, and then `.next` cannot be written once.
#[test]
fn a_failed_rotate_is_tried_again() {
    let rig = Rig::new("rotate-retry", 3);
    let (counted, yard) = (rig.calls.clone(), rig.config.clone());
    let worker = Arc::downgrade(&rig.worker);
    *rig.worker.rotate_with.lock().unwrap() = Some(Box::new(move |old| {
        let n = counted.fetch_add(1, Ordering::SeqCst);
        let new = format!("{NEXT}-{n}");
        rotate_in_store(&yard, old, &new, 30)?;
        match n {
            // The reply is lost: yardd rotated, the worker never heard.
            0 => Err("the reply was lost".to_string()),
            // `.next` cannot be written.
            1 => {
                if let Some(worker) = worker.upgrade() {
                    worker.faults.lock().unwrap().push("write");
                }
                Ok(new)
            }
            _ => {
                if let Some(worker) = worker.upgrade() {
                    worker.faults.lock().unwrap().clear();
                }
                Ok(new)
            }
        }
    }));
    rig.serve();
    rig.settled_on(&format!("{NEXT}-2"));
    assert_eq!(rig.calls.load(Ordering::SeqCst), 3);
}

/// A rotate writes `.next`, but yardd refuses the register with it; the
/// register with `token_file` then succeeds. That ends the rotate as failed:
/// `.next` is removed, nothing is `registering`, and the pause before another
/// try is honoured.
#[test]
fn a_refused_next_then_a_register_with_the_old_file_backs_off() {
    let mut rig = Rig::new("rotate-refused", 3);
    // Heartbeats consider a rotate every 50 ms: a pause that cannot lapse
    // during the test, however slow the host, so one rotate begins.
    Arc::get_mut(&mut rig.worker).unwrap().rotate_pause = Duration::from_secs(3600);
    let counted = rig.calls.clone();
    // A token yardd never issued: its register is refused.
    *rig.worker.rotate_with.lock().unwrap() = Some(Box::new(move |_| {
        counted.fetch_add(1, Ordering::SeqCst);
        Ok("yard_worker_lane-host-never-issued-token".to_string())
    }));
    rig.serve();
    rig.settled_on(OLD);
    wait_until("the failed rotate to be recorded", || {
        let rotation = rig.worker.rotation.lock().unwrap();
        rotation.failed.is_some() && !rotation.registering && !rotation.busy
    });
    assert_eq!(rig.calls.load(Ordering::SeqCst), 1);
    {
        let rotation = rig.worker.rotation.lock().unwrap();
        assert!(
            !rotation.registering,
            "still registering after the fallback"
        );
        assert!(
            rotation.failed.is_some(),
            "the failed rotate was not recorded"
        );
    }
    // The ack's expiry is still under seven days, but the pause holds.
    let soon = i64::try_from(epoch_ms(SystemTime::now())).unwrap() + DAY;
    rig.worker.consider_rotate(0, soon);
    assert_eq!(rig.worker.rotates_begun.load(Ordering::SeqCst), 1);
}

/// After the first register, token and files already hold `OLD` before the
/// rotate thread `consider_rotate` spawned has asked yardd. The rotate is held
/// at a gate, so the in-flight state is certain, not timed: then `settled_on`
/// must not hold until the gate opens.
#[test]
fn settled_on_old_holds_before_the_rotate_thread_has_run() {
    let mut rig = Rig::new("rotate-slow-thread", 3);
    // The invalid token fails the rotate once the gate opens: a pause that
    // cannot lapse, so no heartbeat starts a second rotate and calls the
    // gated closure again.
    Arc::get_mut(&mut rig.worker).unwrap().rotate_pause = Duration::from_secs(3600);
    let counted = rig.calls.clone();
    let entered = Arc::new(AtomicBool::new(false));
    let open = Arc::new(AtomicBool::new(false));
    let (entered_in, open_in) = (entered.clone(), open.clone());
    *rig.worker.rotate_with.lock().unwrap() = Some(Box::new(move |_| {
        entered_in.store(true, Ordering::SeqCst);
        while !open_in.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(5));
        }
        counted.fetch_add(1, Ordering::SeqCst);
        Ok("yard_worker_lane-host-never-issued-token".to_string())
    }));
    rig.serve();
    wait_until("the rotate to be in flight", || {
        entered.load(Ordering::SeqCst)
    });
    // Token and files already hold OLD, yet the rotate has not answered.
    wait_until("the first register", || {
        rig.worker.live.load(Ordering::SeqCst) != 0
            && rig.worker.token() == OLD
            && rig.file().as_deref() == Some(OLD)
    });
    {
        let rotation = rig.worker.rotation.lock().unwrap();
        assert!(rotation.busy, "the rotate is in flight, so busy");
    }
    assert_eq!(rig.calls.load(Ordering::SeqCst), 0);
    open.store(true, Ordering::SeqCst);
    rig.settled_on(OLD);
    assert_eq!(rig.calls.load(Ordering::SeqCst), 1);
    assert_eq!(rig.worker.rotates_begun.load(Ordering::SeqCst), 1);
}

/// Files a rotate left, as if the worker died at that step: `token_file`
/// holds `OLD`, `.next` holds `NEXT`, rotated in the store; with `used`,
/// yardd had registered `NEXT` already.
fn left_half_done(name: &str, used: bool) -> Rig {
    let rig = Rig::new(name, 30);
    rotate_in_store(&rig.config, OLD, NEXT, 30).unwrap();
    if used {
        store(&rig.config)
            .token_used(id_of(&rig.config, NEXT), "net:127.0.0.1")
            .unwrap();
        assert!(!rig.live(OLD));
    }
    rotate::write_next(&rig.token_file(), NEXT).unwrap();
    rig
}

/// Died after `.next` was written, before the register with it.
#[test]
fn a_worker_that_died_before_registering_with_next_recovers() {
    let rig = left_half_done("died-before-register", false);
    rig.serve();
    rig.settled_on(NEXT);
    assert!(!rig.live(OLD));
}

/// Died after yardd registered `.next`, before the rename.
#[test]
fn a_worker_that_died_before_the_rename_recovers() {
    let rig = left_half_done("died-before-rename", true);
    rig.serve();
    rig.settled_on(NEXT);
}

/// The rename fails: no process or push has `.next`'s token, the worker
/// serves nothing on that connection, and each register after it, with
/// `.next` still there, tries the rename again until it works.
#[test]
fn a_rename_that_fails_is_done_at_a_later_register() {
    let rig = left_half_done("rename-fails", false);
    rig.worker.faults.lock().unwrap().push("rename");
    rig.serve();
    wait_until("two registers with .next, each failing its rename", || {
        rig.worker.fault_hits.load(Ordering::SeqCst) >= 2
    });
    assert_eq!(rig.worker.token(), OLD, "a process was given .next's token");
    assert!(rig.next_file().exists());
    assert_eq!(rig.file().as_deref(), Some(OLD));
    assert_eq!(rig.worker.live.load(Ordering::SeqCst), 0, "served on .next");
    rig.worker.faults.lock().unwrap().clear();
    rig.settled_on(NEXT);
}

/// The directory sync after the rename fails: the rename is not taken as
/// done, nothing is served until a register syncs it, and then the renamed
/// token is the worker's.
#[test]
fn a_sync_that_fails_is_done_at_a_later_register() {
    let rig = left_half_done("sync-fails", false);
    rig.worker.faults.lock().unwrap().push("sync");
    rig.serve();
    wait_until("two registers, each failing its sync", || {
        rig.worker.fault_hits.load(Ordering::SeqCst) >= 2
    });
    assert_eq!(rig.worker.token(), OLD, "the rename was taken as durable");
    assert_eq!(rig.file().as_deref(), Some(NEXT));
    assert!(!rig.next_file().exists());
    assert_eq!(rig.worker.live.load(Ordering::SeqCst), 0, "served unsynced");
    rig.worker.faults.lock().unwrap().clear();
    rig.settled_on(NEXT);
}

/// A rotate that fails after `.next` was made, with the token file read-only
/// as the install has it, is tried again: the leftover `.next` is replaced.
#[test]
fn a_rotate_that_fails_after_next_was_made_is_tried_again_on_the_installed_layout() {
    let rig = Rig::new("rotate-installed", 3);
    fs::set_permissions(rig.token_file(), fs::Permissions::from_mode(0o400)).unwrap();
    let (counted, yard) = (rig.calls.clone(), rig.config.clone());
    let worker = Arc::downgrade(&rig.worker);
    *rig.worker.rotate_with.lock().unwrap() = Some(Box::new(move |old| {
        let n = counted.fetch_add(1, Ordering::SeqCst);
        let new = format!("{NEXT}-{n}");
        rotate_in_store(&yard, old, &new, 30)?;
        if let Some(worker) = worker.upgrade() {
            let mut faults = worker.faults.lock().unwrap();
            faults.clear();
            // The first try fails once `.next` is sealed: whole, read-only.
            if n == 0 {
                faults.push("sealed");
            }
        }
        Ok(new)
    }));
    rig.worker.faults.lock().unwrap().push("sealed");
    rig.serve();
    rig.settled_on(&format!("{NEXT}-1"));
    assert!(rig.worker.fault_hits.load(Ordering::SeqCst) >= 1);
    assert!(rig.calls.load(Ordering::SeqCst) >= 2);
}

/// The register with `.next` is refused while the host is still
/// connected: both files remain, the worker keeps the token it had, and a
/// later try is accepted.
#[test]
fn a_register_refused_while_the_host_is_connected_keeps_both_files() {
    let rig = left_half_done("still-connected", false);
    // Another link holds the host, on the old token.
    let addr = rig.worker.config.yardd.clone();
    let mut holder = TcpStream::connect(&addr).unwrap();
    let register = Message::Register {
        host: "lane-host".to_string(),
        token: OLD.to_string(),
        version: protocol::VERSION.to_string(),
        build: protocol::BUILD.to_string(),
        clones: PathBuf::from("clones"),
        worktrees: PathBuf::from("worktrees"),
        guards: Some(Vec::new()),
        update: None,
        jobs: Vec::new(),
        pinned: false,
        tools: None,
        scope: Default::default(),
    };
    holder.write_all(register.line().as_bytes()).unwrap();
    let mut reader = BufReader::new(holder.try_clone().unwrap());
    let mut line = String::new();
    std::io::BufRead::read_line(&mut reader, &mut line).unwrap();
    assert!(line.contains("registered"), "{line}");
    wait_until("the holder in the table", || {
        rig.shared.workers.get("lane-host").is_some()
    });

    let before = rig.worker.token();
    match rig.worker.connect_once() {
        Err(WorkerError::Refused(reason)) => assert!(reason.contains("connected"), "{reason}"),
        other => panic!("not refused: {other:?}"),
    }
    assert!(rig.next_file().exists());
    assert_eq!(rig.file().as_deref(), Some(OLD));
    assert_eq!(rig.worker.token(), before, "no process gets .next");
    // The next try is the file's token, and also refused: nothing removed.
    assert!(matches!(
        rig.worker.connect_once(),
        Err(WorkerError::Refused(_))
    ));
    assert!(rig.next_file().exists());

    drop((holder, reader));
    rig.serve();
    wait_until("a later try to register", || {
        rig.worker.live.load(Ordering::SeqCst) != 0
    });
    // Whichever token it registered with, one file remains.
    wait_until("one token file", || !rig.next_file().exists());
}

/// Both tokens dead: both files remain and no try succeeds until a new
/// token is written to `token_file`; it registers and removes `.next`.
#[test]
fn with_both_tokens_dead_the_worker_waits_for_a_new_token_file() {
    let rig = left_half_done("both-dead", false);
    store(&rig.config)
        .revoke_tokens(&Revoke::Identity("worker:lane-host"), "admin")
        .unwrap();
    for _ in 0..4 {
        assert!(matches!(
            rig.worker.connect_once(),
            Err(WorkerError::Refused(_))
        ));
    }
    assert!(rig.next_file().exists());
    assert_eq!(rig.file().as_deref(), Some(OLD));

    let fresh = "yard_worker_lane-host-fresh-token-for-rotate-tests";
    let now = store(&rig.config).now().0;
    store(&rig.config)
        .issue_token(&new_token(fresh, 30, now), "admin")
        .unwrap();
    fs::write(rig.token_file(), format!("{fresh}\n")).unwrap();
    rig.serve();
    rig.settled_on(fresh);
}

/// A rotate asked for while the connection is still being registered, with
/// `registered.stop` taking its time, hangs up on that connection all the
/// same: the worker then registers with the replacement.
#[test]
fn a_rotate_that_starts_before_the_connection_is_live_still_hangs_it_up() {
    let dir = temp_dir("rotate-registering");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let mut worker = Worker::new(worker_config(&dir, &addr, OLD)).unwrap();
    let (hold, held) = std::sync::mpsc::channel();
    *worker.stop_hold.lock().unwrap() = Some(held);
    *worker.rotate_with.lock().unwrap() = Some(Box::new(|_| Ok(NEXT.to_string())));
    worker.rotate_rest = Duration::from_secs(3600);
    let worker = Arc::new(worker);
    let stop = Arc::new(AtomicBool::new(false));
    {
        let (worker, stop) = (worker.clone(), stop.clone());
        std::thread::spawn(move || {
            while !stop.load(Ordering::SeqCst) {
                let _ = worker.connect_once();
                std::thread::sleep(Duration::from_millis(20));
            }
        });
    }
    let (mut first, register) = {
        let stream = accept_bounded(&listener);
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let register = read(&mut reader).unwrap().unwrap();
        (FakeYardd { stream, reader }, register)
    };
    assert!(
        matches!(&register, Message::Register { token, .. } if token == OLD),
        "{register:?}"
    );
    let soon = i64::try_from(epoch_ms(SystemTime::now())).unwrap() + 3 * DAY;
    first.send(&Message::Registered {
        lease_secs: 7200,
        stop: Vec::new(),
        token_expires_at: Some(soon),
    });
    // The worker is held in `registered.stop`, not yet the live connection:
    // the rotate writes `.next` and hangs up on it all the same.
    let end = read(&mut first.reader);
    assert!(
        matches!(end, Ok(None)),
        "yardd's connection was not hung up: {end:?}"
    );
    assert_eq!(worker.live.load(Ordering::SeqCst), 0);
    hold.send(()).unwrap();
    let (_second, register) = accept_with(&listener, 7200, Vec::new());
    assert!(
        matches!(&register, Message::Register { token, .. } if token == NEXT),
        "{register:?}"
    );
    stop.store(true, Ordering::SeqCst);
    worker.hang_up(worker.registered.load(Ordering::SeqCst));
}

/// A job running across a rotate ends as it would have, a push asked for
/// during it waits and lands with the new token, and no push or process has
/// `.next`'s token before the worker registers with it.
#[test]
fn a_rotate_leaves_a_running_job_and_a_waiting_push_whole() {
    use crate::ports::git::Worktree;
    let rig = Rig::new("rotate-job-push", 30);
    seed_repo(&rig.dir);
    // t-1 is open and placed on the host, so the new registration's stop
    // list keeps its job.
    let ticket = store(&rig.config)
        .new_ticket(&crate::store::NewTicket {
            github_issue: None,
            repo: "example/widgets".to_string(),
            title: "Rotating".to_string(),
            body: String::new(),
            kind: crate::store::TicketKind::Task,
            internal: false,
            blocked_by: Vec::new(),
            tier: crate::types::Tier::Normal,
        })
        .unwrap()
        .id;
    assert_eq!(ticket, TicketId(1));
    store(&rig.config)
        .append_event(
            ticket,
            crate::dispatcher::PLACED,
            &serde_json::json!({"host": "lane-host"}),
        )
        .unwrap();
    let lane = rig.dir.join("lane");
    fs::create_dir_all(&lane).unwrap();
    rig.serve();
    wait_until("the worker to register", || {
        rig.shared.workers.get("lane-host").is_some()
    });
    let connection = rig.shared.workers.get("lane-host").unwrap();
    let git = |connection: &Connection, call: GitCall| {
        connection
            .call(|id| Message::Git {
                id,
                ticket: TicketId(1),
                base_branch: "main".to_string(),
                reopens: 0,
                call,
                token: None,
            })
            .unwrap()
    };
    let worktree: Worktree = match git(
        &connection,
        GitCall::Worktree {
            repo: "example/widgets".to_string(),
        },
    ) {
        Message::Reply { ok, .. } => serde_json::from_value(ok).unwrap(),
        other => panic!("{other:?}"),
    };
    fs::write(worktree.path.join("widget.txt"), "built\n").unwrap();
    let committed = git(
        &connection,
        GitCall::Commit {
            worktree: worktree.clone(),
            message: "Add the widget".to_string(),
        },
    );
    assert!(matches!(committed, Message::Reply { .. }), "{committed:?}");

    // A job that runs until `go` exists.
    let mut order = check_order(&lane);
    order.check.as_mut().unwrap().check = "while [ ! -f go ]; do sleep 0.05; done".to_string();
    let key = "t-1-check-1000-1";
    let started = connection
        .call(|id| Message::Launch {
            id,
            key: key.to_string(),
            order: Box::new(order),
            token: None,
        })
        .unwrap();
    assert!(matches!(started, Message::Started { .. }), "{started:?}");

    // The rotate is held at its ask, with the gate taken and the token not
    // yet replaced.
    let (asking, asked) = std::sync::mpsc::channel();
    let (proceed, proceeds) = std::sync::mpsc::channel::<()>();
    let proceeds = Mutex::new(proceeds);
    let (counted, yard) = (rig.calls.clone(), rig.config.clone());
    *rig.worker.rotate_with.lock().unwrap() = Some(Box::new(move |old| {
        asking.send(()).unwrap();
        proceeds.lock().unwrap().recv().unwrap();
        let new = format!("{NEXT}-{}", counted.fetch_add(1, Ordering::SeqCst));
        rotate_in_store(&yard, old, &new, 30)?;
        Ok(new)
    }));
    let soon = i64::try_from(epoch_ms(SystemTime::now())).unwrap() + 3 * DAY;
    rig.worker
        .consider_rotate(rig.worker.live.load(Ordering::SeqCst), soon);
    asked.recv().unwrap();

    let pushing = {
        let (connection, worktree) = (connection.clone(), worktree.clone());
        std::thread::spawn(move || {
            connection.call(|id| Message::Git {
                id,
                ticket: TicketId(1),
                base_branch: "main".to_string(),
                reopens: 0,
                call: GitCall::Push {
                    worktree,
                    own_last_push: None,
                },
                token: None,
            })
        })
    };
    wait_until("the push to wait for the rotate", || {
        rig.worker.gate.waiting() == 1
    });
    assert!(!on_remote(&rig.dir, "refs/heads/yard/t-1"), "landed early");
    assert_eq!(rig.worker.token(), OLD, "a process was given a new token");
    proceed.send(()).unwrap();
    rig.settled_on(&format!("{NEXT}-0"));

    wait_until("the push to land", || {
        on_remote(&rig.dir, "refs/heads/yard/t-1")
    });
    assert_eq!(
        *rig.worker.pushed_with.lock().unwrap(),
        vec![format!("{NEXT}-0")],
        "the push ran with the token it found, not the new one"
    );
    // Its caller was on the connection the rotate hung up.
    let _ = pushing.join().unwrap();

    // The job ran across the rotate, which touched nothing it ran under, and
    // ends as it would have: its supervisor writes `exit` 0.
    fs::write(lane.join("go"), "").unwrap();
    let exit = rig.dir.join("worker-jobs").join(key).join("exit");
    wait_until("the job to end", || exit.exists());
    assert_eq!(fs::read_to_string(&exit).unwrap().trim(), "0");
    // And yardd hears of it on the connection the rotate made.
    wait_until("the job's finished on the new connection", || {
        rig.shared
            .workers
            .get("lane-host")
            .is_some_and(|connection| connection.has_finished(key))
    });
}

/// Failed rotates pause `rotate_pause`, doubling, and never past the
/// worker's own `backoff_max`, not the production 30 s.
#[test]
fn failed_rotates_double_their_pause_up_to_the_workers_backoff_max() {
    let rig = Rig::with_backoff(
        "rotate-cap",
        30,
        Duration::from_millis(10),
        Duration::from_millis(50),
    );
    let mut failed = None;
    let mut pauses = Vec::new();
    for _ in 0..5 {
        let pause = rig.worker.rotate_pause(failed);
        pauses.push(pause.as_millis());
        failed = Some((Instant::now(), pause));
    }
    assert_eq!(pauses, [10, 20, 40, 50, 50]);
}
