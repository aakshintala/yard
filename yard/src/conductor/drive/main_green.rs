//! `main:<owner>/<name>:green:<sha>`: a role told when main passes at a
//! commit or a later one (`docs/design/roles.md`, section 2a). A commit whose
//! run failed, or has not finished, does not count.
//!
//! Holds: the read of where main passed since a commit, and when an add is
//! refused.
//!
//! Edit it for: what counts as main passing for a commitment.

use std::collections::HashMap;
use std::sync::Arc;

use super::Settings;
use crate::config::Config;
use crate::ports::PortError;
use crate::ports::github::{GitHub, main_counted};
use crate::store::{StoreError, Trigger};
use crate::types::CommitSha;

/// Main as a wait on one commit sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MainSince {
    /// Main's history holds the commit.
    pub(crate) on_main: bool,
    /// The newest commit at or after it that passed; none when main's
    /// history does not hold it, as a force push can leave it.
    pub(crate) green: Option<CommitSha>,
}

/// Where main has passed since each of `shas`, by the `counted` checks. It
/// reads back as far as each commit, so a pass that main has long moved on
/// from is still found.
pub fn main_since<G: GitHub + ?Sized>(
    github: &G,
    repo: &str,
    shas: &[&str],
    counted: &[String],
) -> Result<Vec<MainSince>, PortError> {
    let mut passed: HashMap<CommitSha, bool> = HashMap::new();
    let mut seen = Vec::new();
    for sha in shas {
        let commits = github.base_commits_from(repo, sha)?;
        let on_main = commits.is_some();
        let mut green = None;
        for commit in commits.unwrap_or_default() {
            let passes = match passed.get(&commit) {
                Some(passes) => *passes,
                None => {
                    let passes = github.commit_passed(repo, &commit.0, counted)?;
                    passed.insert(commit.clone(), passes);
                    passes
                }
            };
            if passes {
                green = Some(commit);
                break;
            }
        }
        seen.push(MainSince { on_main, green });
    }
    Ok(seen)
}

/// Refuse an add of `main:<repo>:green:<sha>` for a repo the config does not
/// name, a commit main does not hold, or one main has passed since. `read` is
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
        Some(MainSince { on_main: false, .. }) | None => {
            Err(refused(format!("{sha} is not a commit of main")))
        }
        Some(MainSince {
            green: Some(green), ..
        }) => Err(refused(format!(
            "main has passed there already, at {}, act on it now",
            &green.0[..green.0.len().min(7)]
        ))),
        Some(_) => Ok(()),
    }
}
