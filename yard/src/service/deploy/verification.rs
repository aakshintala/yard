//! Optional verification during the deploy's workers step. Holds the off-thread
//! task and its deploy-scoped report beside the store, not in the store an undo
//! restores. Edit for verification waiting, cancellation and reporting; no state
//! migration or verifier is enabled here.

use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};

use serde::{Deserialize, Serialize};

/// A verifier must stop writing when cancelled, including before a repair.
/// Opening its own store connection and doing check/repair/check belongs to it.
pub(super) type Verify = Arc<dyn Fn(Arc<AtomicBool>) -> Result<Report, String> + Send + Sync>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Report {
    pub checked: usize,
    pub rebuilt: Vec<String>,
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
            if report.rebuilt.is_empty() {
                "none".to_string()
            } else {
                report.rebuilt.join(", ")
            }
        ),
        ResultState::Failed { reason } => format!("State verification failed: {reason}"),
    }
}

pub(super) struct Task {
    deploy: i64,
    receive: mpsc::Receiver<Result<Report, String>>,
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
    pub fn start(database: &Path, deploy: i64, verify: Verify) -> Result<Self, String> {
        write(database, deploy, ResultState::Waiting)?;
        let (send, receive) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = cancelled.clone();
        std::thread::Builder::new()
            .name("deploy-verification".into())
            .spawn(move || {
                let _ = send.send(verify(stop));
            })
            .map_err(|e| e.to_string())?;
        Ok(Self {
            deploy,
            receive,
            cancelled,
            result: None,
        })
    }

    /// Consume a ready result before enforcing the deadline, just as a host
    /// already back is accepted on a late engine turn. Never joins a slow task.
    pub fn poll(&mut self, database: &Path, expired: bool) -> Option<bool> {
        if self.result.is_some() {
            return self.result;
        }
        let result = match self.receive.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) if expired => {
                self.cancelled.store(true, Ordering::Release);
                Err("did not finish within the workers deadline".to_string())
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
            send.send(result).unwrap();
            assert_eq!(task.poll(&database, true), Some(expected));
            assert_eq!(read(&database, 1).unwrap(), Some(state));
            assert!(!task.cancelled.load(Ordering::Acquire));
        }
    }
}
