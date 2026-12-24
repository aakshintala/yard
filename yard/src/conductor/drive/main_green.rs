//! `main:<owner>/<name>:green:<sha>`: a role told when main passes at a
//! commit or a later one (`docs/design/roles.md`, section 2a). A commit whose
//! run failed, or has not finished, does not count.
//!
//! Holds: the read of where main passed since a commit, and when an add is
//! refused.
//!
//! Edit it for: what counts as main passing for a commitment.

use std::sync::Arc;

use super::Settings;
use crate::config::Config;
use crate::ports::PortError;
use crate::ports::github::{BaseCi, GitHub, main_counted};
use crate::store::{StoreError, Trigger};
use crate::types::CommitSha;

/// The commits of main looked at, newest first: the most one read lists.
const HISTORY: usize = 100;

/// Main as a wait on one commit sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MainSince {
    /// The commit is among main's newest [`HISTORY`].
    pub listed: bool,
    /// The newest commit at or after it that passed. One no longer listed is
    /// older than all of them.
    pub green: Option<CommitSha>,
}

/// Where main has passed since each of `shas`, by the `counted` checks, from
/// one read of its history.
pub fn main_since<G: GitHub + ?Sized>(
    github: &G,
    repo: &str,
    shas: &[&str],
    counted: &[String],
) -> Result<Vec<MainSince>, PortError> {
    let commits = github.base_commits(repo, HISTORY)?;
    let at: Vec<Option<usize>> = shas
        .iter()
        .map(|sha| commits.iter().position(|commit| commit.0.starts_with(sha)))
        .collect();
    let oldest = commits.len().saturating_sub(1);
    let deepest = at.iter().map(|at| at.unwrap_or(oldest)).max().unwrap_or(0);
    let mut newest_green = None;
    for (index, commit) in commits.iter().enumerate().take(deepest + 1) {
        if github.commit_main_state(repo, &commit.0, counted)? == BaseCi::Green {
            newest_green = Some(index);
            break;
        }
    }
    Ok(at
        .into_iter()
        .map(|at| MainSince {
            listed: at.is_some(),
            green: newest_green
                .filter(|green| *green <= at.unwrap_or(oldest))
                .map(|green| commits[green].clone()),
        })
        .collect())
}

/// Refuse an add of `main:<repo>:green:<sha>` for a repo the config does not
/// name, a commit main does not list, or one main has passed since. `read` is
/// [`main_since`]; any other trigger passes.
pub fn check_main_green_add<E: From<StoreError>>(
    config: &Arc<Config>,
    trigger: &str,
    read: impl FnOnce(&str, &[&str], &[String]) -> Result<Vec<MainSince>, E>,
) -> Result<(), E> {
    let Ok(Trigger::MainGreen { repo, sha }) = Trigger::parse(trigger) else {
        return Ok(());
    };
    let refused =
        |why: String| -> E { StoreError::Board(format!("{trigger} is refused: {why}")).into() };
    if !config.repos.contains_key(&repo) {
        return Err(refused(format!("the config names no repo {repo}")));
    }
    let settings = Settings::new(config.clone(), &repo);
    let (main, required) = (settings.main_checks(), settings.required_checks());
    let seen = read(&repo, &[&sha], main_counted(&main, &required))?;
    match seen.first() {
        Some(MainSince { listed: false, .. }) | None => Err(refused(format!(
            "{sha} is not among the newest {HISTORY} commits of main"
        ))),
        Some(MainSince {
            green: Some(green), ..
        }) => Err(refused(format!(
            "main has passed there already, at {}, act on it now",
            &green.0[..green.0.len().min(7)]
        ))),
        Some(_) => Ok(()),
    }
}
