//! `run:<owner>/<name>:<run id>:ended`: a role told when one workflow run
//! ends (`docs/design/roles.md`, section 2a).
//!
//! Holds: when an add is refused, and what the `due` post says of a run.
//!
//! Edit it for: what a `run:` commitment says or refuses.

use std::sync::Arc;

use crate::config::Config;
use crate::ports::github::WorkflowRun;
use crate::store::{StoreError, Trigger};

/// How `run` ended and its link; `None` while it has not ended.
pub fn run_end_line(run: &WorkflowRun) -> Option<String> {
    (run.status == "completed").then(|| {
        let conclusion = run.conclusion.as_deref().unwrap_or("no conclusion");
        format!("run {} ended: {conclusion}, {}", run.id, run.url)
    })
}

/// What is said of a run that cannot be read, for `why`.
pub fn run_unreadable_line(repo: &str, run: i64, why: Option<&str>) -> String {
    let why = why.unwrap_or("GitHub has no such run, or it was deleted");
    format!("run {run} of {repo} can't be read: {why}")
}

/// Refuse an add of a `run:` trigger for a repo the config does not name, a
/// run that cannot be read and one that has ended. `read` reads the run; any
/// other trigger passes.
pub fn check_run_ended_add<E: From<StoreError> + std::fmt::Display>(
    config: &Arc<Config>,
    trigger: &str,
    read: impl FnOnce(&str, i64) -> Result<Option<WorkflowRun>, E>,
) -> Result<(), E> {
    let Ok(Trigger::RunEnded { repo, run }) = Trigger::parse(trigger) else {
        return Ok(());
    };
    let refused =
        |why: String| -> E { StoreError::Board(format!("{trigger} is refused: {why}")).into() };
    if !config.repos.contains_key(&repo) {
        return Err(refused(format!("the config names no repo {repo}")));
    }
    match read(&repo, run) {
        Err(error) => Err(refused(run_unreadable_line(
            &repo,
            run,
            Some(&error.to_string()),
        ))),
        Ok(None) => Err(refused(run_unreadable_line(&repo, run, None))),
        Ok(Some(found)) => match run_end_line(&found) {
            Some(line) => Err(refused(format!("{line}; act on it now"))),
            None => Ok(()),
        },
    }
}
