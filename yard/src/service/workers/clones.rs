//! `yardd`'s own clone of a repo, and the orders that have a host make or
//! remove its own (`docs/design/repo-add.md`, section 8). Nothing calls these
//! on its own: a host takes a repo's tickets once it has its clone, so the
//! command that adds a repo (not built) decides which hosts get one.
#![allow(dead_code)]

use std::path::Path;

use crate::config::Config;
use crate::ports::PortError;
use crate::ports::git::live::clones::github_origin;
use crate::ports::git::live::{LiveGit, repo_path};
use crate::ports::job_runner::remote::Workers;
use crate::worker::protocol::Message;

/// What a host answered.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum HostAnswer {
    Done,
    /// Nothing was sent: the text names the host and, when `yardd` refused
    /// its worker's `register`, why. A worker at another version is such a
    /// host.
    NotConnected(String),
}

/// Have `host` clone `repo`.
pub(crate) fn clone_on(workers: &Workers, host: &str, repo: &str) -> Result<HostAnswer, PortError> {
    order(workers, host, repo, |id| Message::CloneRepo {
        id,
        repo: repo.to_string(),
        github_token: None,
    })
}

/// Have `host` remove its clone of `repo`.
pub(crate) fn remove_on(
    workers: &Workers,
    host: &str,
    repo: &str,
) -> Result<HostAnswer, PortError> {
    order(workers, host, repo, |id| Message::RemoveClone {
        id,
        repo: repo.to_string(),
    })
}

fn order(
    workers: &Workers,
    host: &str,
    repo: &str,
    call: impl FnOnce(u64) -> Message,
) -> Result<HostAnswer, PortError> {
    repo_path(repo)?;
    let Some(connection) = workers.get(host) else {
        let why = workers
            .sent(host)
            .and_then(|sent| sent.refused)
            .map_or_else(String::new, |reason| format!(": {reason}"));
        return Ok(HostAnswer::NotConnected(format!(
            "host {host} is not connected{why}"
        )));
    };
    connection.call(call)?;
    Ok(HostAnswer::Done)
}

/// Clone `repo` to `yardd`'s own `clones` root, with the App token `yard
/// credential` gives its git.
pub(crate) fn clone_here(config: &Config, yard: &Path, repo: &str) -> Result<(), PortError> {
    own_git(config, yard, repo).make_clone(repo, &github_origin(repo))
}

/// Remove `yardd`'s own clone of `repo`.
pub(crate) fn remove_here(config: &Config, yard: &Path, repo: &str) -> Result<(), PortError> {
    own_git(config, yard, repo).remove_clone(repo)
}

/// `yardd`'s git for `repo`, on its configured base branch.
fn own_git(config: &Config, yard: &Path, repo: &str) -> LiveGit {
    let configured = config.repos.get(repo).cloned();
    let repo = configured.unwrap_or_else(crate::config::Repo::unnamed);
    crate::cli::live_git(config, yard, &repo.base_branch)
}
