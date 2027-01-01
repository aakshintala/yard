//! The `count:<n>` commitments' checks (roles.md section 2a): run at each
//! boundary, one at a time, on a thread of their own, each in a `yard
//! count-check` process; the tick stores what they read.
//!
//! Holds: the boundary last checked, and the checks now running.
//!
//! Edit it for: when the checks run, and how one is run and stopped.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant};

use crate::service::work_log::WorkLog;
use crate::store::{Store, StoreError};
use crate::types::Timestamp;

/// How long a check's process may live: its query has a second, and past
/// this the process itself is stuck.
const PROCESS_TIME: Duration = Duration::from_secs(10);

/// Read one commitment's number: the store's file, the role and the SQL.
type Count = Arc<dyn Fn(&Path, &str, &str) -> Result<i64, String> + Send + Sync>;

pub(super) struct Checks {
    count: Count,
    /// The boundary last checked, or the one yardd started in: a boundary
    /// missed while it was down is not made up.
    boundary: Option<i64>,
    /// The results of the checks now running; closed when all have run.
    running: Option<Receiver<(i64, Result<i64, String>)>>,
    /// Where its thread's CPU is counted.
    work: Arc<WorkLog>,
}

impl Default for Checks {
    fn default() -> Checks {
        let exe = std::env::current_exe().unwrap_or_else(|_| "yardd".into());
        Checks::running(exe)
    }
}

impl Checks {
    /// Checks run by the `yard` command of `exe`, this program's own file.
    pub(super) fn running(exe: PathBuf) -> Checks {
        Checks::counting(Arc::new(move |path, role, sql| {
            in_process_of_its_own(&exe, path, role, sql)
        }))
    }

    fn counting(count: Count) -> Checks {
        Checks {
            count,
            boundary: None,
            running: None,
            work: Arc::default(),
        }
    }

    /// Count the CPU of its thread in `work`.
    pub(super) fn noting(self, work: Arc<WorkLog>) -> Checks {
        Checks { work, ..self }
    }

    /// Store what the running checks have read, then start the checks of a
    /// boundary not yet checked. A boundary reached while checks still run
    /// is checked once they end.
    pub(super) fn tick(&mut self, store: &Store, now: Timestamp) -> Result<(), StoreError> {
        while let Some(running) = &self.running {
            match running.try_recv() {
                Ok((id, read)) => store.record_count(id, read)?,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => self.running = None,
            }
        }
        let width = store.count_boundary_ms();
        let boundary = now.0.div_euclid(width) * width;
        let Some(last) = self.boundary else {
            self.boundary = Some(boundary);
            return Ok(());
        };
        if boundary <= last || self.running.is_some() {
            return Ok(());
        }
        let checks = store.count_checks()?;
        self.boundary = Some(boundary);
        if checks.is_empty() {
            return Ok(());
        }
        let path = store.count_path()?;
        let count = self.count.clone();
        let work = self.work.clone();
        let (send, receive) = channel();
        std::thread::Builder::new()
            .name("counts".to_string())
            .spawn(move || {
                let _cpu = work.cpu_span("count checks");
                for check in checks {
                    let read = count(&path, &check.role, &check.query);
                    if send.send((check.id, read)).is_err() {
                        return;
                    }
                }
            })
            .map_err(|error| StoreError::Lookup(format!("starting the count checks: {error}")))?;
        self.running = Some(receive);
        Ok(())
    }
}

/// Run `yard count-check`, whose exit ends a query still running.
fn in_process_of_its_own(exe: &Path, path: &Path, role: &str, sql: &str) -> Result<i64, String> {
    let failed = |error: std::io::Error| format!("running the check: {error}");
    let mut child = Command::new(crate::ports::git::live::cli_binary(exe))
        .arg("count-check")
        .arg(path)
        .arg(role)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(failed)?;
    if let Some(mut stdin) = child.stdin.take() {
        // A child that ended already says why on stderr.
        let _ = stdin.write_all(sql.as_bytes());
    }
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().map_err(failed)? {
            break status;
        }
        if started.elapsed() > PROCESS_TIME {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!(
                "stopped: the check ran past {} seconds",
                PROCESS_TIME.as_secs()
            ));
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let mut said = String::new();
    if status.success() {
        if let Some(mut out) = child.stdout.take() {
            out.read_to_string(&mut said).map_err(failed)?;
        }
        return said
            .trim()
            .parse()
            .map_err(|_| "the check gave no number".to_string());
    }
    if let Some(mut err) = child.stderr.take() {
        err.read_to_string(&mut said).map_err(failed)?;
    }
    match said.trim() {
        "" => Err(format!("the check ended with {status}")),
        said => Err(said.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::ports::clock::fake::FakeClock;

    /// Removes a store's files when dropped.
    struct Files(PathBuf);

    impl Drop for Files {
        fn drop(&mut self) {
            for suffix in ["", "-wal", "-shm"] {
                let _ = std::fs::remove_file(format!("{}{suffix}", self.0.display()));
            }
        }
    }

    const TEN_MINUTES: i64 = 600_000;

    /// Tick until the running checks have ended and been stored.
    fn finish(checks: &mut Checks, store: &Store, now: i64) {
        while checks.running.is_some() {
            std::thread::yield_now();
            checks.tick(store, Timestamp(now)).unwrap();
        }
    }

    #[test]
    fn checks_run_one_at_a_time_and_only_at_a_boundary_reached_since_the_start() {
        let path = crate::testing::temp_path("count-boundaries.db");
        drop(Files(path.clone()));
        let _files = Files(path.clone());
        let store = Store::open(&path, Arc::new(FakeClock::new(Timestamp(1_000)))).unwrap();
        for _ in 0..2 {
            store
                .add_count_commitment("flywheel", "count:5", "select 1", "look", 10, false, None)
                .unwrap();
        }
        let ran = Arc::new(Mutex::new(Vec::new()));
        let at_once = Arc::new(AtomicUsize::new(0));
        let (ran_in, at_once_in) = (ran.clone(), at_once.clone());
        let mut checks = Checks::counting(Arc::new(move |_, role, _| {
            assert_eq!(at_once_in.fetch_add(1, Ordering::SeqCst), 0);
            ran_in.lock().unwrap().push(role.to_string());
            at_once_in.fetch_sub(1, Ordering::SeqCst);
            Ok(2)
        }));

        // Started after several boundaries went by: none is made up.
        for now in [5 * TEN_MINUTES + 1, 6 * TEN_MINUTES - 1] {
            checks.tick(&store, Timestamp(now)).unwrap();
            assert!(checks.running.is_none());
        }
        checks.tick(&store, Timestamp(6 * TEN_MINUTES)).unwrap();
        finish(&mut checks, &store, 6 * TEN_MINUTES);
        checks.tick(&store, Timestamp(6 * TEN_MINUTES + 1)).unwrap();

        assert!(checks.running.is_none());
        assert_eq!(ran.lock().unwrap().len(), 2);
        let last: Vec<Option<i64>> = store
            .commitments(None, &[crate::store::CommitmentState::Open])
            .unwrap()
            .iter()
            .map(|one| one.count)
            .collect();
        assert_eq!(last, [Some(2), Some(2)]);
    }
}
