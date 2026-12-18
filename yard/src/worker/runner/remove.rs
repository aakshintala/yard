//! The runner's `remove`: a job's directories go once `yardd` holds its log
//! whole and its ticket is closed (D-350-1, D21; t-620). The worker decides
//! when; the runner, which owns the job dirs, checks the job has ended.

use std::fs;

use super::{Answer, Runner, dir_state};
use crate::ports::PortError;
use crate::ports::job_runner::JobKind;
use crate::ports::job_runner::live::{BASE_SUFFIX, BASE_WAIT, RERUN_SUFFIX, check_key};
use crate::worker::protocol::JobDirState;
use crate::worker::{failed, key_kind, key_ticket};

impl Runner {
    /// Under the ticket's lock, remove the job dir under `key`, and a
    /// check's base run and rerun with it. Refused, removing nothing, while
    /// any of them has not ended (a lost one, whose supervisor died, has), a thread of this runner still waits on it,
    /// or a check's wait for its base run has not ended.
    pub(crate) fn remove(&self, key: &str) -> Result<Answer, PortError> {
        check_key(key)?;
        let kind = key_kind(key).ok_or_else(|| failed(format!("{key} is not a job's key")))?;
        let ticket = key_ticket(key).ok_or_else(|| failed(format!("key {key} names no ticket")))?;
        // Children first, so an interrupted removal leaves the parent, whose
        // key a later scan still finds and retries.
        let mut keys = Vec::new();
        if kind == JobKind::Check {
            // A split check's test job has a rerun and base run of its own.
            let test = crate::ports::job_runner::split::test_key(key);
            keys.push(format!("{test}{RERUN_SUFFIX}"));
            keys.push(format!("{test}{BASE_SUFFIX}"));
            keys.push(test);
            keys.push(format!("{key}{RERUN_SUFFIX}"));
            keys.push(format!("{key}{BASE_SUFFIX}"));
        }
        keys.push(key.to_string());
        self.locked(ticket, || {
            let watching = self.lock_watching().clone();
            let dirs: Vec<_> = keys
                .iter()
                .map(|key| (key, self.config.state.join(key)))
                .filter(|(_, dir)| dir.is_dir())
                .collect();
            for (key, dir) in &dirs {
                let ended = matches!(dir_state(dir), JobDirState::Ended | JobDirState::Lost)
                    && !dir.join(BASE_WAIT).exists()
                    && !watching.contains(*key);
                if !ended {
                    return Err(failed(format!("{key} has not ended")));
                }
            }
            for (key, dir) in &dirs {
                match fs::remove_dir_all(dir) {
                    Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                        return Err(failed(format!("removing {key}: {error}")));
                    }
                    _ => {}
                }
            }
            Ok(())
        })??;
        Ok(Answer::Value(serde_json::Value::Null))
    }
}
