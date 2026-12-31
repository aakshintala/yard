//! The runner's git commands: each `Git` port call a worker sends, run under
//! the ticket's lock and its fences, and the plain `git` commands a review
//! checkout takes.

use std::fs;
use std::path::Path;

use super::{Answer, CLOSED, Peer, REMOVED, Runner};
use crate::ports::PortError;
use crate::ports::git::Git;
use crate::ports::git::live::LiveGit;
use crate::types::TicketId;
use crate::worker::protocol::GitCall;
use crate::worker::{failed, write_tombstone};

impl Runner {
    /// Run one `Git` port call under the ticket's lock, unless the
    /// connection that carried it has closed by then, or the ticket has a
    /// tombstone ([`Runner::closed`]) and the call is not one of the cleanup
    /// calls ([`GitCall::cleanup`]). Making a worktree clears a removal, or
    /// a close from an earlier reopening generation.
    pub(super) fn git(
        &self,
        peer: &Peer,
        ticket: TicketId,
        base_branch: &str,
        reopens: u64,
        call: GitCall,
        token: Option<String>,
    ) -> Result<Answer, PortError> {
        let git_failed = |message: String| PortError::Failed {
            port: "git",
            message,
        };
        let name = ticket.to_string();
        if let Some(worktree) = call.worktree()
            && worktree.branch != format!("yard/{name}")
        {
            return Err(git_failed(format!(
                "worktree {} is on {}, not {name}'s branch",
                worktree.path.display(),
                worktree.branch
            )));
        }
        let mut git = LiveGit::new(&self.config.clones, &self.config.worktrees);
        git.credential_config = LiveGit::credential_config_from_env();
        git.main = base_branch.to_string();
        git.yard = Some(self.config.yard.clone());
        // The lane's token, never this host's own: a job can plant
        // programs in the worktree that git would run with it.
        git.url = self.config.url.clone();
        git.token = token;
        let value = self.locked(&name, || {
            if !peer.open() {
                return Err(git_failed(format!(
                    "git for {name}: the connection that sent it has dropped"
                )));
            }
            let closed = self.closed(&name);
            // Unknown and legacy close contents have generation zero; only
            // a strictly later reopening can clear a close.
            let tombstone = fs::read(&closed).ok();
            let removed_only = tombstone.as_deref().is_some_and(|t| t == REMOVED);
            let closed_at = tombstone
                .as_deref()
                .and_then(|t| {
                    std::str::from_utf8(t)
                        .ok()?
                        .strip_prefix("closed ")?
                        .trim()
                        .parse::<u64>()
                        .ok()
                })
                .unwrap_or(0);
            match &tombstone {
                Some(_) if call.makes_worktree() && (removed_only || reopens > closed_at) => {
                    fs::remove_file(&closed).map_err(|e| git_failed(e.to_string()))?;
                }
                Some(_) if !call.cleanup() && !call.scratch() => {
                    return Err(git_failed(format!("git for {name}: {name} is closed")));
                }
                _ => {}
            }
            match call {
                GitCall::RemoveWorktree { .. } if tombstone.is_none() => {
                    write_tombstone(&closed, REMOVED).map_err(|e| git_failed(e.to_string()))?;
                }
                // The worker sends `delete_branch` here before it deletes the
                // branch, the last step of a close.
                GitCall::DeleteBranch { .. } => {
                    let close = if reopens == 0 {
                        CLOSED.to_vec()
                    } else {
                        format!("closed {reopens}\n").into_bytes()
                    };
                    write_tombstone(&closed, &close).map_err(|e| git_failed(e.to_string()))?;
                    return Ok(serde_json::Value::Null);
                }
                _ => {}
            }
            let json = |value: Result<serde_json::Value, serde_json::Error>| {
                value.map_err(|e| git_failed(e.to_string()))
            };
            match call {
                GitCall::Worktree { repo } => {
                    json(serde_json::to_value(git.worktree(&repo, ticket)?))
                }
                GitCall::FreshWorktree { repo } => {
                    json(serde_json::to_value(git.fresh_worktree(&repo, ticket)?))
                }
                GitCall::Locate {
                    repo,
                    recorded,
                    branch,
                    given_up,
                    start,
                } => json(serde_json::to_value(git.locate(
                    &repo,
                    ticket,
                    &recorded,
                    branch.as_deref(),
                    &start.unwrap_or(if given_up {
                        crate::ports::git::Start::Branch
                    } else {
                        crate::ports::git::Start::Wip
                    }),
                )?)),
                GitCall::Receive {
                    repo,
                    commit,
                    bundle,
                } => json(serde_json::to_value(git.receive_save(
                    &repo,
                    ticket,
                    &commit,
                    bundle.as_deref(),
                )?)),
                GitCall::WorktreeOn { repo, branch } => json(serde_json::to_value(
                    git.worktree_on(&repo, ticket, &branch)?,
                )),
                GitCall::SetAsideSavedCopies { worktree } => {
                    git.set_aside_saved_copies(&worktree)?;
                    json(serde_json::to_value(()))
                }
                GitCall::Changed { worktree } => {
                    json(serde_json::to_value(git.changed(&worktree)?))
                }
                GitCall::Commit { worktree, message } => {
                    json(serde_json::to_value(git.commit(&worktree, &message)?))
                }
                GitCall::CommitPatch {
                    worktree,
                    patch,
                    message,
                } => json(serde_json::to_value(
                    git.commit_patch(&worktree, &patch, &message)?,
                )),
                GitCall::WipTree { worktree } => {
                    json(serde_json::to_value(git.wip_tree(&worktree)?))
                }
                GitCall::CurrentHead { worktree } => {
                    json(serde_json::to_value(git.current_head(&worktree)?))
                }
                GitCall::ConflictsWithMain { worktree, commit } => json(serde_json::to_value(
                    git.conflicts_with_main(&worktree, &commit)?,
                )),
                GitCall::FetchNamedSaved { worktree, body } => json(serde_json::to_value(
                    git.fetch_named_saved(&worktree, &body)?,
                )),
                GitCall::MergeMain { worktree } => {
                    json(serde_json::to_value(git.merge_main(&worktree)?))
                }
                GitCall::AbortMerge { worktree } => {
                    json(serde_json::to_value(git.abort_merge(&worktree)?))
                }
                GitCall::TakeMain { worktree, paths } => {
                    json(serde_json::to_value(git.take_main(&worktree, &paths)?))
                }
                GitCall::RenumberMigrations {
                    worktree,
                    migrations,
                    merge,
                } => json(serde_json::to_value(git.renumber_migrations(
                    &worktree,
                    &migrations,
                    &merge,
                )?)),
                GitCall::UndoRenumber { worktree, head } => {
                    json(serde_json::to_value(git.undo_renumber(&worktree, &head)?))
                }
                GitCall::Reset { worktree, to } => {
                    json(serde_json::to_value(git.reset(&worktree, &to)?))
                }
                GitCall::ResetKeep { worktree, to } => {
                    json(serde_json::to_value(git.reset_keep(&worktree, &to)?))
                }
                GitCall::StrayPaths { worktree } => {
                    json(serde_json::to_value(git.stray_paths(&worktree)?))
                }
                GitCall::DiscardStrays { worktree, to } => {
                    json(serde_json::to_value(git.discard_strays(&worktree, &to)?))
                }
                GitCall::MoveBranch { worktree, from, to } => json(serde_json::to_value(
                    git.move_branch(&worktree, &from, &to)?,
                )),
                GitCall::PushEmpty { worktree, on } => {
                    json(serde_json::to_value(git.push_empty(&worktree, &on)?))
                }
                GitCall::Tree { worktree, commit } => {
                    json(serde_json::to_value(git.tree(&worktree, &commit)?))
                }
                GitCall::SavedHead { worktree } => {
                    json(serde_json::to_value(git.saved_head(&worktree)?))
                }
                GitCall::MainHead { worktree } => {
                    json(serde_json::to_value(git.main_head(&worktree)?))
                }
                GitCall::MergeBase { worktree, commit } => {
                    json(serde_json::to_value(git.merge_base(&worktree, &commit)?))
                }
                GitCall::Parents { worktree, commit } => {
                    json(serde_json::to_value(git.parents(&worktree, &commit)?))
                }
                GitCall::ConflictMarkers { worktree, paths } => json(serde_json::to_value(
                    git.conflict_markers(&worktree, &paths)?,
                )),
                GitCall::IsMainMerge {
                    worktree,
                    commit,
                    onto,
                } => json(serde_json::to_value(
                    git.is_main_merge(&worktree, &commit, &onto)?,
                )),
                GitCall::ReproducesMerge { worktree, commit } => json(serde_json::to_value(
                    git.reproduces_merge(&worktree, &commit)?,
                )),
                GitCall::MergeTree {
                    worktree,
                    ours,
                    theirs,
                } => json(serde_json::to_value(
                    git.merge_tree(&worktree, &ours, &theirs)?,
                )),
                GitCall::Resolution { worktree, commit } => {
                    json(serde_json::to_value(git.resolution(&worktree, &commit)?))
                }
                GitCall::FollowUp {
                    worktree,
                    merge,
                    head,
                } => json(serde_json::to_value(
                    git.follow_up(&worktree, &merge, &head)?,
                )),
                GitCall::ChangedPaths { worktree } => {
                    json(serde_json::to_value(git.changed_paths(&worktree)?))
                }
                GitCall::AlreadyOnMain { worktree } => {
                    json(serde_json::to_value(git.already_on_main(&worktree)?))
                }
                GitCall::DifferFrom { worktree, commit } => {
                    json(serde_json::to_value(git.differ_from(&worktree, &commit)?))
                }
                GitCall::PushedPaths { worktree, source } => {
                    json(serde_json::to_value(git.pushed_paths(&worktree, &source)?))
                }
                GitCall::Workflows { worktree } => {
                    json(serde_json::to_value(git.workflows(&worktree)?))
                }
                GitCall::WorkflowFiles { worktree } => {
                    json(serde_json::to_value(git.workflow_files(&worktree)?))
                }
                GitCall::DiffStat { worktree } => {
                    json(serde_json::to_value(git.diff_stat(&worktree)?))
                }
                GitCall::BranchLines { worktree } => {
                    json(serde_json::to_value(git.branch_lines(&worktree)?))
                }
                GitCall::MovedLines { worktree } => {
                    json(serde_json::to_value(git.moved_lines(&worktree)?))
                }
                GitCall::LinesBetween { worktree, from, to } => json(serde_json::to_value(
                    git.lines_between(&worktree, &from, &to)?,
                )),
                GitCall::Uncommitted { worktree } => {
                    json(serde_json::to_value(git.uncommitted(&worktree)?))
                }
                GitCall::WorktreeDiff { worktree } => {
                    json(serde_json::to_value(git.worktree_diff(&worktree)?))
                }
                GitCall::OnMain { worktree, paths } => {
                    json(serde_json::to_value(git.on_main(&worktree, &paths)?))
                }
                GitCall::HasLine {
                    worktree,
                    commit,
                    path,
                    line,
                } => json(serde_json::to_value(
                    git.has_line(&worktree, &commit, &path, &line)?,
                )),
                GitCall::MainHolds {
                    worktree,
                    path,
                    quotes,
                } => json(serde_json::to_value(
                    git.main_holds(&worktree, &path, &quotes)?,
                )),
                GitCall::BaseHolds {
                    worktree,
                    commit,
                    path,
                    lines,
                    quotes,
                } => json(serde_json::to_value(
                    git.base_holds(&worktree, &commit, &path, &lines, &quotes)?,
                )),
                GitCall::MainDir { worktree, dir } => {
                    json(serde_json::to_value(git.main_dir(&worktree, &dir)?))
                }
                GitCall::DirAt {
                    worktree,
                    commit,
                    dir,
                } => json(serde_json::to_value(git.dir_at(&worktree, &commit, &dir)?)),
                GitCall::AheadOfMain { worktree } => {
                    json(serde_json::to_value(git.ahead_of_main(&worktree)?))
                }
                GitCall::IsAncestor {
                    worktree,
                    ancestor,
                    descendant,
                } => json(serde_json::to_value(git.is_ancestor(
                    &worktree,
                    &ancestor,
                    &descendant,
                )?)),
                GitCall::RemoveWorktree { repo } => {
                    // A sweep sends one call a worktree: its removals share
                    // one listing of Fiber's hub (t-1121).
                    let removed = harness::fiber::forget::reuse_listing_within(
                        std::time::Duration::from_secs(5),
                        || git.remove_worktree(&repo, ticket),
                    );
                    json(serde_json::to_value(removed?))
                }
                GitCall::RemoveScratchCheckout { repo } => json(serde_json::to_value(
                    git.remove_scratch_checkout(&repo, ticket)?,
                )),
                GitCall::ScratchCheckout { repo, commit } => json(serde_json::to_value(
                    git.scratch_checkout(&repo, ticket, &commit)?,
                )),
                GitCall::ClearBuild { repo, paths } => json(serde_json::to_value(
                    git.clear_build(&repo, ticket, paths.as_deref())?,
                )),
                GitCall::State { repo } => json(serde_json::to_value(git.state(&repo, ticket)?)),
                GitCall::UnusedSave { repo, head } => json(serde_json::to_value(git.unused_save(
                    &repo,
                    ticket,
                    head.as_ref(),
                )?)),
                GitCall::RestoreSaved { worktree } => {
                    json(serde_json::to_value(git.restore_saved(&worktree)?))
                }
                GitCall::Bundle {
                    repo,
                    outgoing,
                    kept: true,
                    ..
                } => json(serde_json::to_value(
                    git.bundle_kept(&repo, ticket, outgoing)?,
                )),
                GitCall::Bundle {
                    repo,
                    outgoing,
                    whole,
                    entire,
                    kept: false,
                } => json(serde_json::to_value(
                    git.bundle_with(&repo, ticket, outgoing, whole, entire)?,
                )),
                GitCall::BundlePart { repo, offset } => {
                    json(serde_json::to_value(git.bundle_part(
                        &repo,
                        ticket,
                        offset,
                        crate::ports::git::live::bundle::BUNDLE_PART_MAX,
                    )?))
                }
                GitCall::ClosedWorkflows { repo } => {
                    json(serde_json::to_value(git.closed_workflows(&repo, ticket)?))
                }
                // Every write to the remote goes from the worker's own
                // repository, never from here, where a lane can write.
                // `delete_branch` only writes the tombstone, above.
                GitCall::Push { .. }
                | GitCall::SaveWip { .. }
                | GitCall::DeleteBranch { .. }
                | GitCall::SaveClosed { .. }
                | GitCall::DeleteClosed { .. } => Err(git_failed(format!(
                    "git for {name}: the runner pushes nothing; the worker pushes \
                     from its own repository"
                ))),
            }
        })??;
        Ok(Answer::Value(value))
    }
}

/// The `git -C dir args` command: `env` added for this command only, every
/// inherited `GIT_` name removed, never a credential prompt, and neither the
/// user's global config nor the system's read. A review job runs as this
/// user and can write `~/.gitconfig` (a `core.hooksPath`, an
/// `init.templateDir`): a later checkout must not read it.
fn git_command(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> std::process::Command {
    let mut command = std::process::Command::new("git");
    command
        .args(["-c", "core.fsync=committed", "-c", "core.fsyncMethod=batch"])
        .arg("-C")
        .arg(dir)
        .args(args)
        .stdin(std::process::Stdio::null())
        .env("LC_ALL", "C");
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("GIT_") {
            command.env_remove(name);
        }
    }
    command
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .envs(env.iter().copied());
    command
}

/// Run [`git_command`]. Fails with git's stderr, which never holds `env`.
pub(super) fn git(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> Result<(), PortError> {
    let mut command = git_command(dir, args, env);
    let shown = args.first().copied().unwrap_or("git");
    let output = command
        .output()
        .map_err(|error| failed(format!("git {shown}: cannot start git: {error}")))?;
    match output.status.success() {
        true => Ok(()),
        false => Err(failed(format!(
            "git {shown} in {}: {}",
            dir.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        ))),
    }
}

/// What `git <args>` prints in `dir`.
pub(super) fn git_out(dir: &Path, args: &[&str]) -> Result<String, PortError> {
    let output = git_command(dir, args, &[])
        .output()
        .map_err(|error| failed(format!("git: cannot start git: {error}")))?;
    match output.status.success() {
        true => Ok(String::from_utf8_lossy(&output.stdout).into_owned()),
        false => Err(failed("git failed".to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A review job runs as the review runner's user and can write that
    /// user's `~/.gitconfig`; the runner's own git commands must not read it.
    #[test]
    fn the_runners_git_ignores_the_users_global_config() {
        let home = crate::testing::temp_path("gitcfg");
        let _ = fs::remove_dir_all(&home);
        fs::create_dir_all(&home).unwrap();
        fs::write(
            home.join(".gitconfig"),
            "[core]\n\thooksPath = /tmp/evil-hooks\n",
        )
        .unwrap();
        let ask = |mut command: std::process::Command| {
            let output = command.env("HOME", &home).env_remove("XDG_CONFIG_HOME");
            String::from_utf8(output.output().unwrap().stdout).unwrap()
        };
        // The control: plain git, with this HOME, sees the planted setting.
        let mut plain = crate::testing::command("git");
        plain.args(["config", "--get", "core.hooksPath"]);
        plain.env_remove("GIT_CONFIG_GLOBAL");
        assert!(ask(plain).contains("evil-hooks"));
        // The runner's command does not.
        let ours = git_command(&home, &["config", "--get", "core.hooksPath"], &[]);
        assert_eq!(ask(ours), "");
        let fsync = git_command(&home, &["config", "--get", "core.fsync"], &[]);
        assert_eq!(ask(fsync).trim(), "committed");
        let method = git_command(&home, &["config", "--get", "core.fsyncMethod"], &[]);
        assert_eq!(ask(method).trim(), "batch");
        let _ = fs::remove_dir_all(&home);
    }
}
