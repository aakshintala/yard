//! The `run:<owner>/<name>:<run id>:ended` commitments: each waited-on run is
//! read on the PR refresh.

use super::Dispatcher;
use crate::conductor::{ConductorError, run_end_line, run_unreadable_line};
use crate::ports::PortError;

impl Dispatcher {
    /// Fire the waits whose run has ended or can no longer be read.
    pub(super) fn fire_run_waits(&self) {
        let waits = match self.store.run_waits() {
            Ok(waits) => waits,
            Err(error) => {
                eprintln!("yardd: reading the run commitments: {error}");
                return;
            }
        };
        for (id, repo, run) in waits {
            if self
                .config
                .repos
                .get(&repo)
                .is_some_and(|settings| settings.access_only)
            {
                continue;
            }
            let line = match self.lanes.workflow_run(&repo, run) {
                Ok(Some(found)) => run_end_line(&found),
                Ok(None) => Some(run_unreadable_line(&repo, run, None)),
                // A rate limit or an outage passes: read it again later.
                Err(ConductorError::Port(PortError::RateLimited { message, .. })) => {
                    eprintln!("yardd: reading run {run} of {repo}: {message}");
                    None
                }
                Err(error) => Some(run_unreadable_line(&repo, run, Some(&error.to_string()))),
            };
            if let Some(line) = line
                && let Err(error) = self.store.fire_run_ended(id, &line)
            {
                eprintln!("yardd: firing on run {run} of {repo}: {error}");
            }
        }
    }
}
