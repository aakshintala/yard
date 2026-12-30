//! The worker's side of `clone_repo` and `remove_clone`: it gets the
//! read-only token a clone needs, hands the order to the runner and reports
//! its repos again.

use super::super::protocol::{CallError, Message};
use super::super::{Link, Worker, failed};
use crate::ports::git::live::repo_path;
use crate::ports::job_runner::LaneToken;

impl Worker {
    /// Answer `clone_repo`. The name is checked before anything runs.
    pub(super) fn clone_order(&self, link: &Link, id: u64, repo: String) -> Message {
        let token = repo_path(&repo)
            .map_err(|error| CallError::from_port(&error))
            .and_then(|_| {
                self.github_token(&repo)
                    .map_err(|error| CallError::from_port(&failed(error)))
            });
        match token {
            Ok(token) => self.clones_changed(
                link,
                Message::CloneRepo {
                    id,
                    repo,
                    github_token: Some(LaneToken(token)),
                },
            ),
            Err(error) => Message::Error { id, error },
        }
    }

    /// Forward a call that changes the runner's clones, and report them again
    /// ahead of the answer, so `yardd` knows them when it has it.
    pub(super) fn clones_changed(&self, link: &Link, call: Message) -> Message {
        let reply = self.forward(link, call);
        if matches!(reply, Message::Reply { .. }) {
            self.send_capacity(link);
        }
        reply
    }
}
