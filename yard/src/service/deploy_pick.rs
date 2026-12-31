//! `yard deploy pick [<sha>]`: the commit of main to deploy `yardd` and its
//! workers from (worker.md, section 9a). It prints a commit, never deploys,
//! and never waits for a run: green is a completed push run whose conclusion
//! is `success`, read as the red-main hold reads main
//! ([`GitHub::commit_ci`]); anything else is not green.

use serde_json::json;

use crate::cli::{CliError, Output};
use crate::config::Config;
use crate::ports::PortError;
use crate::ports::github::{CommitCi, GitHub};

/// How far back on main the pick looks for a green commit.
pub(crate) const LOOKBACK: usize = 50;

/// The build this binary is from: the first 12 hex characters of its commit,
/// stamped as `YARD_BUILD` by `build.rs` (the environment's value wins).
/// `None` when it was built outside a git checkout.
pub(crate) fn running_build() -> Option<&'static str> {
    option_env!("YARD_BUILD")
        .filter(|build| !build.is_empty() && build.chars().all(|c| c.is_ascii_hexdigit()))
}

/// What the pick answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Pick {
    /// Build this commit. `rollback_from` is the running build when the
    /// commit is older than it.
    Picked {
        sha: String,
        rollback_from: Option<String>,
    },
    /// Nothing to build: why, and the newest green commit if there is one.
    Refused {
        reason: String,
        last_green: Option<String>,
    },
}

/// Pick from main's last [`LOOKBACK`] commits: `wanted` when it is green,
/// else the newest green one. `running` is the running build, a prefix of
/// its commit.
pub(crate) fn pick(
    github: &dyn GitHub,
    repo: &str,
    wanted: Option<&str>,
    running: Option<&str>,
) -> Result<Pick, PortError> {
    let commits = github.base_commits(repo, LOOKBACK)?;
    let mut last_green = None;
    for commit in &commits {
        if github.commit_ci(repo, &commit.0)? == CommitCi::Green {
            last_green = Some(commit.0.clone());
            break;
        }
    }
    // No green commit in the last 50: nothing is deployable, a named older
    // green commit included.
    let Some(newest) = last_green.clone() else {
        let reason = match wanted {
            Some(wanted) => match github.commit_ci(repo, wanted)? {
                CommitCi::Green => none_green(),
                state => format!("{wanted} {}; {}", said(&state), none_green()),
            },
            None => none_green(),
        };
        return Ok(Pick::Refused {
            reason,
            last_green: None,
        });
    };
    let sha = match wanted {
        None => newest,
        // A commit older than the list is read too: a green push run on
        // main at it shows it was main's head once.
        Some(wanted) => match github.commit_ci(repo, wanted)? {
            CommitCi::Green => wanted.to_string(),
            state => {
                let reason = format!("{wanted} {}", said(&state));
                return Ok(Pick::Refused { reason, last_green });
            }
        },
    };
    Ok(Pick::Picked {
        rollback_from: rollback(&commits, &sha, running),
        sha,
    })
}

/// The running build when `sha` is older than it on main: the build is
/// among the listed commits and `sha` comes after it, or is not listed. A
/// build not on main's list says nothing.
fn rollback(
    commits: &[crate::types::CommitSha],
    sha: &str,
    running: Option<&str>,
) -> Option<String> {
    let running = running?;
    let at = |want: &dyn Fn(&str) -> bool| commits.iter().position(|c| want(&c.0));
    let running_at = at(&|c| c.starts_with(running))?;
    let sha_at = at(&|c| c == sha);
    match sha_at {
        Some(sha_at) if sha_at <= running_at => None,
        _ => Some(running.to_string()),
    }
}

fn none_green() -> String {
    format!("no commit in main's last {LOOKBACK} has a passing full run; nothing to deploy")
}

/// A commit that is not green, in words.
fn said(state: &CommitCi) -> String {
    match state {
        CommitCi::Green => "has a passing full run".to_string(),
        CommitCi::Missing => "has no full run on main".to_string(),
        CommitCi::Running(status) => format!("has a full run not finished ({status})"),
        CommitCi::Ended(how) => format!("has a full run that ended {how}"),
    }
}

/// Pick a uniquely published release, or the latest published release.
pub(crate) fn pick_release(commits: &[String], wanted: Option<&str>) -> Pick {
    let selected = match wanted {
        Some(sha)
            if commits
                .iter()
                .filter(|commit| commit.as_str() == sha)
                .count()
                == 1 =>
        {
            Some(sha.to_string())
        }
        Some(_) => None,
        None => commits
            .first()
            .filter(|sha| commits.iter().filter(|other| *other == *sha).count() == 1)
            .cloned(),
    };
    match selected {
        Some(sha) => Pick::Picked {
            sha,
            rollback_from: None,
        },
        None => Pick::Refused {
            reason: match wanted {
                Some(sha) => format!("{sha} has no unique published release"),
                None => "no unique published release is available".to_string(),
            },
            last_green: None,
        },
    }
}

/// Public-release equivalent of `run`, requiring no GitHub login.
pub(crate) fn run_release(
    lanes: &dyn crate::service::Lanes,
    sha: Option<&str>,
) -> Result<Output, CliError> {
    if let Some(sha) = sha {
        full_hash(sha).map_err(|why| CliError::Service(format!("deploy pick: {why}")))?;
    }
    let commits = lanes
        .public_yard_releases()
        .map_err(|error| CliError::Service(format!("deploy pick: {error}")))?;
    Ok(output(
        crate::config::YARD_REPO,
        pick_release(&commits, sha),
    ))
}

/// The repo the pick reads: the one named, or yard's own
/// ([`Config::own_repo`]).
pub(crate) fn repo_of(config: &Config, repo: Option<&str>) -> Result<String, CliError> {
    if config.github.is_none() {
        return Err(CliError::Service(format!(
            "deploy pick: {}",
            crate::ports::github::NOT_CONNECTED
        )));
    }
    if let Some(repo) = repo {
        if !config.repos.contains_key(repo) {
            return Err(CliError::Service(format!(
                "deploy pick: {repo} is not a served repo"
            )));
        }
        return Ok(repo.to_string());
    }
    config.own_repo().map(str::to_string).ok_or_else(|| {
        CliError::Service(format!(
            "deploy pick: name the repo with --repo, one of: {}; or set [service] own_repo in \
             yard.toml to yard's own",
            config.repos.keys().cloned().collect::<Vec<_>>().join(", ")
        ))
    })
}

/// Refuse a commit not named by its full hash.
pub(crate) fn full_hash(sha: &str) -> Result<(), String> {
    match sha.len() == 40 && sha.chars().all(|c| c.is_ascii_hexdigit()) {
        true => Ok(()),
        false => Err(format!(
            "{sha:?} is not a full commit hash: give all 40 hex characters"
        )),
    }
}

/// `yard deploy pick`: exit 0 with the commit on the first line, exit 1
/// refused with the reason and the last green commit.
pub(crate) fn run(github: &dyn GitHub, repo: &str, sha: Option<&str>) -> Result<Output, CliError> {
    run_from(github, repo, sha, running_build())
}

/// [`run`] with the running build given.
fn run_from(
    github: &dyn GitHub,
    repo: &str,
    sha: Option<&str>,
    running: Option<&str>,
) -> Result<Output, CliError> {
    if let Some(sha) = sha {
        full_hash(sha).map_err(|why| CliError::Service(format!("deploy pick: {why}")))?;
    }
    let picked = pick(github, repo, sha, running)
        .map_err(|e| CliError::Service(format!("deploy pick: {e}")))?;
    Ok(output(repo, picked))
}

fn output(repo: &str, picked: Pick) -> Output {
    let (value, text, code) = match picked {
        Pick::Picked { sha, rollback_from } => {
            let mut text = sha.clone();
            if let Some(from) = &rollback_from {
                text.push_str(&format!("\nthis is a rollback from {from}"));
            }
            let value = json!({"repo": repo, "sha": sha, "rollback_from": rollback_from});
            (value, text, 0)
        }
        Pick::Refused { reason, last_green } => {
            let text = match &last_green {
                Some(green) => format!("refused: {reason}; the last green commit is {green}"),
                None => format!("refused: {reason}"),
            };
            let value = json!({"repo": repo, "refused": reason, "last_green": last_green});
            (value, text, 1)
        }
    };
    Output {
        value,
        text,
        code,
        raw: false,
        notes: Vec::new(),
    }
}

#[cfg(test)]
#[path = "deploy_pick/tests.rs"]
mod tests;
