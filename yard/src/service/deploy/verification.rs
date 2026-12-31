//! Verification during the deploy's workers step, which a start that filled or
//! rebuilt the kept ticket state calls for (docs/design/worker.md, section 9a).
//! Holds the check of that state, the off-thread task it runs in, and its
//! deploy-scoped report beside the store, not in the store an undo restores.
//! Edit for what is verified, and for waiting, cancellation and reporting.

use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};

use serde::{Deserialize, Serialize};

use crate::StoreConfig;
use crate::config::Live;
use crate::ports::clock::Clock;
use crate::store::{Store, StoreError};
use crate::types::Timestamp;

/// A verifier must stop writing when cancelled, including before a repair.
/// Opening its own store connection and doing check/repair/check belongs to it.
pub(super) type Verify = Arc<dyn Fn(Arc<AtomicBool>) -> Result<Report, String> + Send + Sync>;

/// The check of every open ticket's kept state against its events, on a
/// connection of its own.
pub(super) fn kept_states(config: Live, clock: Arc<dyn Clock>) -> Verify {
    Arc::new(move |cancelled| {
        let store = Store::open_configured(&config.get(), clock.clone())
            .map_err(|error| format!("the store did not open: {error}"))?;
        let result = check_states(&store, &|| cancelled.load(Ordering::Acquire));
        match &result {
            Ok(report) => eprintln!(
                "yardd: deploy: the kept state of {} open tickets is their events'; rebuilt: {}",
                report.checked,
                report.names()
            ),
            Err(error) => eprintln!("yardd: deploy: the kept state failed its check: {error}"),
        }
        result
    })
}

/// Check, rebuild once the tickets that differ, and check again: an error
/// that names those that still differ.
pub(crate) fn check_states(store: &Store, stop: &dyn Fn() -> bool) -> Result<Report, String> {
    let first = store.check_states(None, stop).map_err(|e| e.to_string())?;
    let mut rebuilt = Vec::new();
    for found in &first.differs {
        if stop() {
            return Err(StoreError::StateCheckStopped.to_string());
        }
        eprintln!(
            "yardd: deploy: {} is rebuilt, its kept state differs: {}",
            found.ticket, found.why
        );
        store
            .rebuild_states_unless(Some(found.ticket), stop)
            .map_err(|error| format!("{} was not rebuilt: {error}", found.ticket))?;
        rebuilt.push(found.ticket.to_string());
    }
    if !rebuilt.is_empty() {
        let again = store.check_states(None, stop).map_err(|e| e.to_string())?;
        if !again.differs.is_empty() {
            let still: Vec<String> = again
                .differs
                .iter()
                .map(|found| format!("{} ({})", found.ticket, found.why))
                .collect();
            return Err(format!(
                "still differs after a rebuild: {}",
                still.join(", ")
            ));
        }
    }
    Ok(Report {
        checked: first.checked,
        rebuilt,
    })
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Report {
    pub checked: usize,
    pub rebuilt: Vec<String>,
}

impl Report {
    fn names(&self) -> String {
        match self.rebuilt.is_empty() {
            true => "none".to_string(),
            false => self.rebuilt.join(", "),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub(super) enum ResultState {
    Waiting,
    Passed(Report),
    Failed { reason: String },
}

#[derive(Serialize, Deserialize)]
struct Record {
    deploy: i64,
    result: ResultState,
}

fn path(database: &Path) -> PathBuf {
    database.with_extension("deploy-verification.json")
}

pub(super) fn read(database: &Path, deploy: i64) -> Result<Option<ResultState>, String> {
    let bytes = match std::fs::read(path(database)) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.to_string()),
    };
    let record: Record = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    Ok((record.deploy == deploy).then_some(record.result))
}

fn write(database: &Path, deploy: i64, result: ResultState) -> Result<(), String> {
    let path = path(database);
    let temporary = path.with_extension("json.partial");
    let bytes = serde_json::to_vec(&Record { deploy, result }).map_err(|e| e.to_string())?;
    std::fs::write(&temporary, bytes).map_err(|e| e.to_string())?;
    std::fs::rename(temporary, path).map_err(|e| e.to_string())
}

pub(super) fn describe(result: &ResultState) -> String {
    match result {
        ResultState::Waiting => "state verification".to_string(),
        ResultState::Passed(report) => format!(
            "State verification passed: {} checked; rebuilt: {}.",
            report.checked,
            report.names()
        ),
        ResultState::Failed { reason } => format!("State verification failed: {reason}"),
    }
}

const LATE: &str = "did not finish within the workers deadline";

/// A check's result, and whether it was done only at or after the deadline.
struct Done {
    late: bool,
    result: Result<Report, String>,
}

pub(super) struct Task {
    deploy: i64,
    receive: mpsc::Receiver<Done>,
    cancelled: Arc<AtomicBool>,
    result: Option<bool>,
}

impl Drop for Task {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

impl Task {
    /// A fresh engine always starts a fresh check, never trusts an old pass.
    pub fn start(
        database: &Path,
        deploy: i64,
        verify: Verify,
        clock: Arc<dyn Clock>,
        by: Timestamp,
    ) -> Result<Self, String> {
        write(database, deploy, ResultState::Waiting)?;
        let (send, receive) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = cancelled.clone();
        std::thread::Builder::new()
            .name("deploy-verification".into())
            .spawn(move || {
                let result = verify(stop);
                // Timed here, not at the poll, which may come much later.
                let late = clock.now() >= by;
                let _ = send.send(Done { late, result });
            })
            .map_err(|e| e.to_string())?;
        Ok(Self {
            deploy,
            receive,
            cancelled,
            result: None,
        })
    }

    /// A check done in time is accepted however late the engine's turn, as a
    /// host already back is; one done late failed. Never joins a slow task.
    pub fn poll(&mut self, database: &Path, expired: bool) -> Option<bool> {
        if self.result.is_some() {
            return self.result;
        }
        let result = match self.receive.try_recv() {
            Ok(Done {
                late: false,
                result,
            }) => result,
            Ok(Done { late: true, .. }) => Err(LATE.to_string()),
            Err(mpsc::TryRecvError::Empty) if expired => {
                self.cancelled.store(true, Ordering::Release);
                Err(LATE.to_string())
            }
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err("verification stopped without a result".to_string())
            }
        };
        let passed = result.is_ok();
        let state = match result {
            Ok(report) => ResultState::Passed(report),
            Err(reason) => ResultState::Failed { reason },
        };
        eprintln!("yardd: deploy-{}: {}", self.deploy, describe(&state));
        self.result = Some(match write(database, self.deploy, state) {
            Ok(()) => passed,
            Err(error) => {
                eprintln!(
                    "yardd: deploy-{}: verification report could not be saved: {error}",
                    self.deploy
                );
                false
            }
        });
        self.result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testing::{execute, store, ticket, value};
    use crate::types::TicketId;

    const NEVER: &dyn Fn() -> bool = &|| false;

    /// Two open tickets with a kept state each.
    fn two() -> (Store, [TicketId; 2]) {
        let store = store().0;
        let ids = ["a", "b"].map(|title| ticket(&store, title, &[]).id);
        for id in ids {
            let noted = serde_json::json!({"text": "seen"});
            store.append_event(id, "diagnostic_note", &noted).unwrap();
        }
        (store, ids)
    }

    fn spoil(store: &Store, id: TicketId) {
        let sql = "UPDATE ticket_state SET record = NULL WHERE ticket = ?1";
        execute(store, sql, [id.0]);
    }

    #[test]
    fn the_check_passes_or_rebuilds_once_what_differs() {
        let (store, ids) = two();
        let report = |rebuilt: Vec<String>| Report {
            checked: 2,
            rebuilt,
        };
        assert_eq!(check_states(&store, NEVER), Ok(report(Vec::new())));

        spoil(&store, ids[1]);
        let mended = Ok(report(vec![ids[1].to_string()]));
        assert_eq!(check_states(&store, NEVER), mended);
        assert_eq!(check_states(&store, NEVER), Ok(report(Vec::new())));
    }

    /// Whatever a rebuild writes for the ticket is spoiled again.
    #[test]
    fn a_ticket_that_still_differs_after_its_rebuild_fails_the_check() {
        let (store, ids) = two();
        spoil(&store, ids[0]);
        for on in ["INSERT", "UPDATE"] {
            let sql = format!(
                "CREATE TRIGGER spoil_{on} AFTER {on} ON ticket_state
                 WHEN new.ticket = {} AND new.record IS NOT NULL
                 BEGIN UPDATE ticket_state SET record = NULL WHERE ticket = new.ticket; END",
                ids[0].0
            );
            execute(&store, &sql, []);
        }
        let failed = check_states(&store, NEVER).unwrap_err();
        assert!(failed.contains("still differs after a rebuild"), "{failed}");
        assert!(failed.contains(&ids[0].to_string()), "{failed}");
        assert!(!failed.contains(&ids[1].to_string()), "{failed}");
    }

    /// Cancelled at any point, it neither passes nor goes on writing.
    #[test]
    fn a_cancelled_check_rebuilds_nothing() {
        let (store, ids) = two();
        spoil(&store, ids[0]);
        assert!(check_states(&store, &|| true).is_err());
        let still = store.check_states(None, NEVER).unwrap().differs;
        assert_eq!(still.len(), 1);
    }

    /// Cancelled once the rebuild has written, before it commits.
    #[test]
    fn a_check_cancelled_during_a_rebuild_commits_nothing() {
        let (store, ids) = two();
        spoil(&store, ids[0]);
        let sql = "SELECT record IS NOT NULL FROM ticket_state WHERE ticket = ?1";
        let written = || -> bool { value(&store, sql, [ids[0].0]) };
        assert!(check_states(&store, &written).is_err());
        assert_eq!(store.check_states(None, NEVER).unwrap().differs.len(), 1);
    }

    #[test]
    fn a_check_done_after_the_deadline_fails_even_when_it_is_ready() {
        let dir = crate::testing::TempDir::new("deploy-verification", "done-late");
        let database = dir.path().join("yard.db");
        let clock = store().1;
        let by = clock.now();
        let verify: Verify = Arc::new(|_| {
            Ok(Report {
                checked: 1,
                rebuilt: Vec::new(),
            })
        });
        let mut task = Task::start(&database, 1, verify, clock, by).unwrap();
        let passed = loop {
            if let Some(passed) = task.poll(&database, false) {
                break passed;
            }
            std::thread::yield_now();
        };
        assert!(!passed);
    }

    /// A late engine turn must not undo a build whose verification has
    /// already passed, nor turn an actual failure into a timeout report.
    #[test]
    fn ready_result_is_reported_even_when_first_polled_after_deadline() {
        let dir = crate::testing::TempDir::new("deploy-verification", "ready-at-deadline");
        let database = dir.path().join("yard.db");
        for (result, expected, state) in [
            (
                Ok(Report {
                    checked: 7,
                    rebuilt: vec!["t-42".to_string()],
                }),
                true,
                ResultState::Passed(Report {
                    checked: 7,
                    rebuilt: vec!["t-42".to_string()],
                }),
            ),
            (
                Err("t-42 still differs".to_string()),
                false,
                ResultState::Failed {
                    reason: "t-42 still differs".to_string(),
                },
            ),
        ] {
            let (send, receive) = mpsc::channel();
            let mut task = Task {
                deploy: 1,
                receive,
                cancelled: Arc::new(AtomicBool::new(false)),
                result: None,
            };
            // Queue completion before the first poll, with no scheduling race.
            send.send(Done {
                late: false,
                result,
            })
            .unwrap();
            assert_eq!(task.poll(&database, true), Some(expected));
            assert_eq!(read(&database, 1).unwrap(), Some(state));
            assert!(!task.cancelled.load(Ordering::Acquire));
        }
    }
}
