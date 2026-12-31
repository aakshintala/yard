//! Read the running build's history before the store starts a yardd run.
//!
//! Edit it for: the git facts supplied to live commitment triggers.

use crate::config::Config;
use crate::ports::git::{Git, Worktree};
use crate::store::{Store, StoreError};
use crate::types::CommitSha;

/// A failed read is recorded as unavailable, so neither startup nor later
/// additions can infer liveness from event ordering for yard's own repo.
pub(crate) fn start(store: &Store, config: &Config, version: &str) -> Result<(), StoreError> {
    let commit = version
        .split_once('+')
        .map(|(_, commit)| commit)
        .unwrap_or("unknown");
    let repo = config.own_repo().unwrap_or("");
    start_with(
        store,
        repo,
        version,
        || {
            if commit.len() < 7 || !commit.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err("version has no valid build commit".into());
            }
            let configured = config
                .repos
                .get(repo)
                .ok_or("yard's own repo is not configured")?;
            let path = config
                .clones
                .join(crate::ports::git::live::repo_path(repo).map_err(|e| e.to_string())?);
            if !path.is_dir() {
                return Err("yard's own clone is missing or unreadable".into());
            }
            let worktree = Worktree {
                path,
                branch: configured.base_branch.clone(),
            };
            let mut git = crate::ports::git::live::LiveGit::new(&config.clones, &config.worktrees);
            git.main = configured.base_branch.clone();
            git.build_history(&worktree, &CommitSha(commit.to_string()))
                .map(|history| history.into_iter().map(|sha| sha.0).collect())
                .map_err(|e| e.to_string())
        },
        |line| eprintln!("{line}"),
    )
}

fn start_with(
    store: &Store,
    repo: &str,
    version: &str,
    read: impl FnOnce() -> Result<Vec<String>, String>,
    mut log: impl FnMut(String),
) -> Result<(), StoreError> {
    let commit = version
        .split_once('+')
        .map(|(_, commit)| commit)
        .unwrap_or("unknown");
    let history = read();
    if let Err(reason) = &history {
        log(format!(
            "yardd: live reminders: build {commit}: {}",
            reason.replace(['\n', '\r'], " ")
        ));
    }
    store.start_yardd_run_with_history(version, Some((repo, history.as_deref().ok())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::CommitmentState;
    use crate::store::testing::{REPO, store, ticket};
    use serde_json::json;

    #[test]
    fn unreadable_build_logs_once_and_leaves_reminder_for_next_start() {
        let (store, _) = store();
        let id = ticket(&store, "waited", &[]).id;
        let commitment = store
            .add_commitment("coordinator", &format!("live:{id}"), "x", 30)
            .unwrap();
        store
            .append_event(
                id,
                "merge.done",
                &json!({"commit": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}),
            )
            .unwrap();
        let mut lines = Vec::new();
        start_with(
            &store,
            REPO,
            "1.0+aaaaaaaaaaaa",
            || Err("unreadable history".into()),
            |line| lines.push(line),
        )
        .unwrap();
        assert_eq!(
            lines,
            ["yardd: live reminders: build aaaaaaaaaaaa: unreadable history"]
        );
        assert_eq!(
            store.commitment(commitment.id).unwrap().state,
            CommitmentState::Open
        );
        start_with(
            &store,
            REPO,
            "1.0+aaaaaaaaaaaa",
            || Ok(vec!["aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into()]),
            |line| lines.push(line),
        )
        .unwrap();
        assert_eq!(lines.len(), 1);
        assert_eq!(
            store.commitment(commitment.id).unwrap().state,
            CommitmentState::Fired
        );
    }
}
