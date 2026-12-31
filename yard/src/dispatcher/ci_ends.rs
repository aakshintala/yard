//! The `ticket:<id>:ci_ended` commitments on tickets yard is not waiting on:
//! their PRs are read here, on the PR refresh.

use crate::ports::github::reader::reading;
use std::sync::Arc;

use super::Dispatcher;

impl Dispatcher {
    /// Fire what has ended on a head no pass is judging.
    pub(super) fn end_unwaited_ci(&self) {
        let waits = match self.store.ci_waits() {
            Ok(waits) => waits,
            Err(error) => {
                eprintln!("yardd: reading the ci_ended commitments: {error}");
                return;
            }
        };
        if waits.is_empty() {
            return;
        }
        let config = Arc::new(self.config.clone());
        for ticket in waits {
            let read = |repo: &str, pr| {
                if self
                    .config
                    .repos
                    .get(repo)
                    .is_some_and(|settings| settings.access_only)
                {
                    return None;
                }
                let _reading = reading("dispatcher::end_unwaited_ci");
                self.lanes
                    .ticket_pr_snapshot(repo, pr)
                    .unwrap_or_else(|error| {
                        eprintln!("yardd: reading the PR of {ticket}: {error}");
                        None
                    })
            };
            if let Err(error) =
                crate::conductor::end_unwaited_ci(&self.store, &config, ticket, read)
            {
                eprintln!("yardd: firing ci_ended on {ticket}: {error}");
            }
        }
    }
}
