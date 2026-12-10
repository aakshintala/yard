//! Identities 22: the worker rotates its issued token with fewer than seven
//! days left, and recovers from a rotate cut short at any step.

use std::sync::atomic::AtomicUsize;

use super::*;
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
    fn new(name: &str, days: i64) -> Rig {
        let dir = temp_dir(name);
        let shared = Arc::new(Shared::new(1));
        let (config, addr) = listen(&dir, shared.clone());
        let now = store(&config).now().0;
        store(&config)
            .issue_token(&new_token(OLD, days, now), "admin")
            .unwrap();
        let mut worker = Worker::new(worker_config(&dir, &addr, OLD)).unwrap();
        worker.heartbeat = Duration::from_millis(50);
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

    /// The worker registered with `token`, which `token_file` alone holds.
    fn settled_on(&self, token: &str) {
        wait_until("the worker to register with one token file", || {
            self.worker.live.load(Ordering::SeqCst) != 0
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
    let connection = rig.shared.workers.get("lane-host").unwrap();
    assert!(connection.alive());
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
    // Heartbeats every 50ms each carry the expiry: none rotates again.
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(rig.calls.load(Ordering::SeqCst), 1);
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

/// The rename fails: `.next` stays, and the next register renames it.
#[test]
fn a_rename_that_fails_is_done_at_the_next_register() {
    let rig = left_half_done("rename-fails", false);
    rig.worker.faults.lock().unwrap().push("rename");
    rig.serve();
    wait_until("the register with .next", || rig.worker.token() == NEXT);
    assert!(rig.next_file().exists());
    assert_eq!(rig.file().as_deref(), Some(OLD));
    rig.worker.faults.lock().unwrap().clear();
    rig.worker.hang_up(rig.worker.live.load(Ordering::SeqCst));
    rig.settled_on(NEXT);
}

/// The directory sync after the rename fails: the rename stands.
#[test]
fn a_sync_that_fails_leaves_the_renamed_token() {
    let rig = left_half_done("sync-fails", false);
    rig.worker.faults.lock().unwrap().push("sync");
    rig.serve();
    rig.settled_on(NEXT);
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
        clones: PathBuf::from("clones"),
        worktrees: PathBuf::from("worktrees"),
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
