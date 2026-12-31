//! The git adapter for a host whose lanes live in its worker (`yard worker`):
//! each call goes over the worker's connection as a `git` message, and the
//! worker runs it with [`super::live::LiveGit`] on its own clones and
//! worktrees. See `docs/design/worker.md` section 3.

use std::sync::Arc;

use serde::de::DeserializeOwned;

use super::live::LiveGit;
use super::live::bundle::{Bundled, Outgoing};
use super::{
    ClosedWorkflows, DirFile, EmptyPush, FileLines, FollowUp, Git, Located, MergeMain, MergeTree,
    Migrations, MovedLines, OnMain, PatchCommit, Renumbered, Resolution, Start, WorkflowFiles,
    Worktree, WorktreeState,
};
use crate::ports::PortError;
use crate::ports::job_runner::remote::{LaneToken, Workers};
use crate::types::{CommitSha, TicketId};
use crate::worker::protocol::{GitCall, JobGitCall, Message};

const PORT: &str = "git";

fn failed(message: String) -> PortError {
    PortError::Failed {
        port: PORT,
        message,
    }
}

/// [`Git`] over a host's worker connection.
pub(crate) struct RemoteGit {
    pub(crate) workers: Arc<Workers>,
    pub(crate) host: String,
    /// The repo's default branch, merged into every lane.
    pub(crate) main: String,
    /// The token each call carries, for the git command's `YARD_TOKEN`.
    pub(crate) lane_token: LaneToken,
    /// Read the ticket's reopen count at each send.
    pub reopens: Arc<dyn Fn(TicketId) -> Result<u64, PortError> + Send + Sync>,
    /// yardd's own git, in this process: where a `workflow_edit` park's
    /// head is kept (parks.md section 3b, D-816-1).
    pub(crate) home: LiveGit,
}

/// The lock that serializes whole park-bundle transfers of one ticket on one host.
pub(crate) fn transfer_lock(host: &str, ticket: TicketId) -> Arc<std::sync::Mutex<()>> {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    static LOCKS: OnceLock<Mutex<HashMap<String, Arc<Mutex<()>>>>> = OnceLock::new();
    let mut locks = LOCKS
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    locks.entry(format!("{host}/{ticket}")).or_default().clone()
}

impl RemoteGit {
    /// Send `call` about `ticket` and read the method's return value.
    fn call<T: DeserializeOwned>(&self, ticket: TicketId, call: GitCall) -> Result<T, PortError> {
        let connection = self
            .workers
            .get(&self.host)
            .ok_or_else(|| PortError::HostDown {
                host: self.host.clone(),
            })?;
        let base_branch = self.main.clone();
        let token = (self.lane_token)(ticket)?;
        let reopens = (self.reopens)(ticket)?;
        let reply = connection.call_for(PORT, |id| Message::Git {
            id,
            ticket,
            base_branch,
            reopens,
            call,
            token,
        })?;
        let Message::Reply { ok, .. } = reply else {
            return Err(failed(format!("unexpected reply to git: {reply:?}")));
        };
        serde_json::from_value(ok).map_err(|e| failed(format!("a git reply: {e}")))
    }

    fn job_call<T: DeserializeOwned>(&self, job: i64, call: JobGitCall) -> Result<T, PortError> {
        let connection = self
            .workers
            .get(&self.host)
            .ok_or_else(|| PortError::HostDown {
                host: self.host.clone(),
            })?;
        let reply = connection.call_for(PORT, |id| Message::JobGit {
            id,
            job,
            base_branch: self.main.clone(),
            call,
            token: None,
        })?;
        let Message::Reply { ok, .. } = reply else {
            return Err(failed(format!("unexpected reply to job git: {reply:?}")));
        };
        serde_json::from_value(ok).map_err(|error| failed(format!("a job git reply: {error}")))
    }

    /// Send a call that works in `worktree`, about the ticket its branch names.
    fn in_worktree<T: DeserializeOwned>(
        &self,
        worktree: &Worktree,
        call: impl FnOnce(Worktree) -> GitCall,
    ) -> Result<T, PortError> {
        let ticket = worktree
            .branch
            .strip_prefix("yard/")
            .and_then(|ticket| ticket.parse::<TicketId>().ok())
            .ok_or_else(|| {
                failed(format!(
                    "branch {} names no ticket (expected yard/t-<n>)",
                    worktree.branch
                ))
            })?;
        self.call(ticket, call(worktree.clone()))
    }
}

impl RemoteGit {
    /// The bundle of `outgoing` the lane host's runner writes for `ticket`.
    fn sent(
        &self,
        repo: &str,
        ticket: TicketId,
        outgoing: Outgoing,
        entire: bool,
    ) -> Result<Bundled, PortError> {
        let call = GitCall::Bundle {
            repo: repo.to_string(),
            outgoing,
            whole: true,
            entire,
            kept: false,
        };
        let bundled: Option<Bundled> = self.call(ticket, call)?;
        bundled.ok_or_else(|| failed(format!("{ticket} has no worktree on {} to send", self.host)))
    }

    /// `receive` a bundle of the lane host's into yardd's own clone. One
    /// that leaves out the base branch is tried first, then again after
    /// fetching the remote's heads, and only then the whole history.
    /// Returns the clone and the commit received.
    fn take_in(
        &self,
        repo: &str,
        bundle: impl Fn(bool) -> Result<Bundled, PortError>,
        receive: impl Fn(&Bundled) -> Result<std::path::PathBuf, PortError>,
    ) -> Result<(std::path::PathBuf, CommitSha), PortError> {
        let first = bundle(false)?;
        if let Ok(clone) = receive(&first) {
            return Ok((clone, first.commit));
        }
        // yardd's clone may be behind the base branch the bundle leaves out:
        // fetch it and try the same bundle again, so the whole history, which
        // a worker message may be too large to carry, comes last.
        if self.home.refresh_base(repo).is_ok()
            && let Ok(clone) = receive(&first)
        {
            return Ok((clone, first.commit));
        }
        let whole = bundle(true)?;
        Ok((receive(&whole)?, whole.commit))
    }
}

impl Git for RemoteGit {
    fn fetch_named_saved(&self, worktree: &Worktree, body: &str) -> Result<Vec<String>, PortError> {
        let body = body.to_string();
        self.in_worktree(worktree, |worktree| GitCall::FetchNamedSaved {
            worktree,
            body,
        })
    }
    fn job_worktree(&self, repo: &str, job: i64, base: &str) -> Result<Worktree, PortError> {
        self.job_call(
            job,
            JobGitCall::Worktree {
                repo: repo.into(),
                base: base.into(),
            },
        )
    }

    fn job_worktree_path(&self, repo: &str, job: i64) -> Result<std::path::PathBuf, PortError> {
        self.job_call(job, JobGitCall::Path { repo: repo.into() })
    }

    fn push_job(
        &self,
        repo: &str,
        job: i64,
        base: &str,
        message: &str,
    ) -> Result<super::JobPush, PortError> {
        self.job_call(
            job,
            JobGitCall::Push {
                repo: repo.into(),
                base: base.into(),
                message: message.into(),
            },
        )
    }

    fn run_job_gate(
        &self,
        repo: &str,
        job: i64,
        gate: &str,
        timeout: std::time::Duration,
    ) -> Result<crate::store::GateResult, PortError> {
        self.job_call(
            job,
            JobGitCall::Gate {
                repo: repo.into(),
                command: gate.into(),
                timeout_secs: timeout.as_secs(),
            },
        )
    }

    fn remove_job_worktree(&self, repo: &str, job: i64) -> Result<(), PortError> {
        self.job_call(job, JobGitCall::Remove { repo: repo.into() })
    }

    fn locate(
        &self,
        repo: &str,
        ticket: TicketId,
        recorded: &Worktree,
        branch: Option<&str>,
        start: &Start,
    ) -> Result<Located, PortError> {
        // A save the remote refused is on yardd's host only: the lane host
        // is sent it first.
        if let Start::Kept(commit) | Start::Commit(commit) = start
            && self.home.keeps(repo, &format!("yard/{ticket}"), commit)?
        {
            let receive = |bundle: Option<String>| -> Result<bool, PortError> {
                let repo = repo.to_string();
                let commit = commit.clone();
                self.call(
                    ticket,
                    GitCall::Receive {
                        repo,
                        commit,
                        bundle,
                    },
                )
            };
            if !receive(None)? && !receive(Some(self.home.bundle_save(repo, ticket, commit)?))? {
                return Err(failed(format!(
                    "{} did not take the kept save {}",
                    self.host, commit.0
                )));
            }
        }
        let repo = repo.to_string();
        let recorded = recorded.clone();
        let branch = branch.map(str::to_string);
        self.call(
            ticket,
            GitCall::Locate {
                repo,
                recorded,
                branch,
                given_up: !matches!(start, Start::Wip | Start::Kept(_)),
                start: Some(start.clone()),
            },
        )
    }

    fn worktree(&self, repo: &str, ticket: TicketId) -> Result<Worktree, PortError> {
        let repo = repo.to_string();
        self.call(ticket, GitCall::Worktree { repo })
    }

    fn fresh_worktree(&self, repo: &str, ticket: TicketId) -> Result<Worktree, PortError> {
        let repo = repo.to_string();
        self.call(ticket, GitCall::FreshWorktree { repo })
    }

    fn worktree_on(
        &self,
        repo: &str,
        ticket: TicketId,
        branch: &str,
    ) -> Result<Option<Worktree>, PortError> {
        let repo = repo.to_string();
        let branch = branch.to_string();
        self.call(ticket, GitCall::WorktreeOn { repo, branch })
    }

    fn set_aside_saved_copies(&self, worktree: &Worktree) -> Result<(), PortError> {
        self.in_worktree(worktree, |worktree| GitCall::SetAsideSavedCopies {
            worktree,
        })
    }

    fn changed(&self, worktree: &Worktree) -> Result<bool, PortError> {
        self.in_worktree(worktree, |worktree| GitCall::Changed { worktree })
    }

    fn commit(&self, worktree: &Worktree, message: &str) -> Result<CommitSha, PortError> {
        let message = message.to_string();
        self.in_worktree(worktree, |worktree| GitCall::Commit { worktree, message })
    }

    fn commit_patch(
        &self,
        worktree: &Worktree,
        patch: &str,
        message: &str,
    ) -> Result<PatchCommit, PortError> {
        let (patch, message) = (patch.to_string(), message.to_string());
        self.in_worktree(worktree, |worktree| GitCall::CommitPatch {
            worktree,
            patch,
            message,
        })
    }

    fn current_head(&self, worktree: &Worktree) -> Result<CommitSha, PortError> {
        self.in_worktree(worktree, |worktree| GitCall::CurrentHead { worktree })
    }

    fn push(
        &self,
        worktree: &Worktree,
        own_last_push: Option<&CommitSha>,
    ) -> Result<CommitSha, PortError> {
        let own_last_push = own_last_push.cloned();
        self.in_worktree(worktree, |worktree| GitCall::Push {
            worktree,
            own_last_push,
        })
    }

    fn move_branch(
        &self,
        worktree: &Worktree,
        from: &CommitSha,
        to: &CommitSha,
    ) -> Result<(), PortError> {
        let (from, to) = (from.clone(), to.clone());
        self.in_worktree(worktree, |worktree| GitCall::MoveBranch {
            worktree,
            from,
            to,
        })
    }

    fn push_empty(&self, worktree: &Worktree, on: &CommitSha) -> Result<EmptyPush, PortError> {
        let on = on.clone();
        self.in_worktree(worktree, |worktree| GitCall::PushEmpty { worktree, on })
    }

    fn wip_tree(&self, worktree: &Worktree) -> Result<String, PortError> {
        self.in_worktree(worktree, |worktree| GitCall::WipTree { worktree })
    }

    fn save_wip(&self, worktree: &Worktree) -> Result<CommitSha, PortError> {
        self.in_worktree(worktree, |worktree| GitCall::SaveWip { worktree })
    }

    fn conflicts_with_main(
        &self,
        worktree: &Worktree,
        commit: &CommitSha,
    ) -> Result<bool, PortError> {
        let commit = commit.clone();
        self.in_worktree(worktree, |worktree| GitCall::ConflictsWithMain {
            worktree,
            commit,
        })
    }

    fn merge_main(&self, worktree: &Worktree) -> Result<MergeMain, PortError> {
        self.in_worktree(worktree, |worktree| GitCall::MergeMain { worktree })
    }

    fn renumber_migrations(
        &self,
        worktree: &Worktree,
        migrations: &Migrations,
        merge: &CommitSha,
    ) -> Result<Option<Renumbered>, PortError> {
        let (migrations, merge) = (migrations.clone(), merge.clone());
        self.in_worktree(worktree, |worktree| GitCall::RenumberMigrations {
            worktree,
            migrations,
            merge,
        })
    }

    fn abort_merge(&self, worktree: &Worktree) -> Result<(), PortError> {
        self.in_worktree(worktree, |worktree| GitCall::AbortMerge { worktree })
    }

    fn take_main(&self, worktree: &Worktree, paths: &[String]) -> Result<(), PortError> {
        let paths = paths.to_vec();
        self.in_worktree(worktree, |worktree| GitCall::TakeMain { worktree, paths })
    }

    fn undo_renumber(
        &self,
        worktree: &Worktree,
        head: &CommitSha,
    ) -> Result<Option<CommitSha>, PortError> {
        let head = head.clone();
        self.in_worktree(worktree, |worktree| GitCall::UndoRenumber {
            worktree,
            head,
        })
    }

    fn reset(&self, worktree: &Worktree, to: &CommitSha) -> Result<(), PortError> {
        let to = to.clone();
        self.in_worktree(worktree, |worktree| GitCall::Reset { worktree, to })
    }

    fn reset_keep(&self, worktree: &Worktree, to: &CommitSha) -> Result<(), PortError> {
        let to = to.clone();
        self.in_worktree(worktree, |worktree| GitCall::ResetKeep { worktree, to })
    }

    fn stray_paths(&self, worktree: &Worktree) -> Result<Vec<String>, PortError> {
        self.in_worktree(worktree, |worktree| GitCall::StrayPaths { worktree })
    }

    fn discard_strays(
        &self,
        worktree: &Worktree,
        to: &CommitSha,
    ) -> Result<Vec<String>, PortError> {
        let to = to.clone();
        self.in_worktree(worktree, |worktree| GitCall::DiscardStrays { worktree, to })
    }

    fn tree(&self, worktree: &Worktree, commit: &CommitSha) -> Result<String, PortError> {
        let commit = commit.clone();
        self.in_worktree(worktree, |worktree| GitCall::Tree { worktree, commit })
    }

    fn saved_head(&self, worktree: &Worktree) -> Result<Option<CommitSha>, PortError> {
        self.in_worktree(worktree, |worktree| GitCall::SavedHead { worktree })
    }

    fn main_head(&self, worktree: &Worktree) -> Result<Option<CommitSha>, PortError> {
        self.in_worktree(worktree, |worktree| GitCall::MainHead { worktree })
    }

    fn merge_base(
        &self,
        worktree: &Worktree,
        commit: &CommitSha,
    ) -> Result<Option<CommitSha>, PortError> {
        let commit = commit.clone();
        self.in_worktree(worktree, |worktree| GitCall::MergeBase { worktree, commit })
    }

    fn parents(
        &self,
        worktree: &Worktree,
        commit: &CommitSha,
    ) -> Result<Vec<CommitSha>, PortError> {
        let commit = commit.clone();
        self.in_worktree(worktree, |worktree| GitCall::Parents { worktree, commit })
    }

    fn conflict_markers(
        &self,
        worktree: &Worktree,
        paths: &[String],
    ) -> Result<Vec<String>, PortError> {
        let paths = paths.to_vec();
        self.in_worktree(worktree, |worktree| GitCall::ConflictMarkers {
            worktree,
            paths,
        })
    }

    fn is_main_merge(
        &self,
        worktree: &Worktree,
        commit: &CommitSha,
        onto: &CommitSha,
    ) -> Result<bool, PortError> {
        let (commit, onto) = (commit.clone(), onto.clone());
        self.in_worktree(worktree, |worktree| GitCall::IsMainMerge {
            worktree,
            commit,
            onto,
        })
    }

    fn reproduces_merge(&self, worktree: &Worktree, commit: &CommitSha) -> Result<bool, PortError> {
        let commit = commit.clone();
        self.in_worktree(worktree, |worktree| GitCall::ReproducesMerge {
            worktree,
            commit,
        })
    }

    fn merge_tree(
        &self,
        worktree: &Worktree,
        ours: &CommitSha,
        theirs: &CommitSha,
    ) -> Result<MergeTree, PortError> {
        let (ours, theirs) = (ours.clone(), theirs.clone());
        self.in_worktree(worktree, |worktree| GitCall::MergeTree {
            worktree,
            ours,
            theirs,
        })
    }

    fn resolution(
        &self,
        worktree: &Worktree,
        commit: &CommitSha,
    ) -> Result<Option<Resolution>, PortError> {
        let commit = commit.clone();
        self.in_worktree(worktree, |worktree| GitCall::Resolution {
            worktree,
            commit,
        })
    }

    fn follow_up(
        &self,
        worktree: &Worktree,
        merge: &CommitSha,
        head: &CommitSha,
    ) -> Result<FollowUp, PortError> {
        let (merge, head) = (merge.clone(), head.clone());
        self.in_worktree(worktree, |worktree| GitCall::FollowUp {
            worktree,
            merge,
            head,
        })
    }

    fn changed_paths(&self, worktree: &Worktree) -> Result<Vec<String>, PortError> {
        self.in_worktree(worktree, |worktree| GitCall::ChangedPaths { worktree })
    }

    fn already_on_main(&self, worktree: &Worktree) -> Result<Option<OnMain>, PortError> {
        self.in_worktree(worktree, |worktree| GitCall::AlreadyOnMain { worktree })
    }

    fn differ_from(
        &self,
        worktree: &Worktree,
        commit: &CommitSha,
    ) -> Result<Vec<String>, PortError> {
        let commit = commit.clone();
        self.in_worktree(worktree, |worktree| GitCall::DifferFrom {
            worktree,
            commit,
        })
    }

    fn pushed_paths(&self, worktree: &Worktree, source: &str) -> Result<Vec<String>, PortError> {
        let source = source.to_string();
        self.in_worktree(worktree, |worktree| GitCall::PushedPaths {
            worktree,
            source,
        })
    }

    fn workflows(&self, worktree: &Worktree) -> Result<Vec<String>, PortError> {
        self.in_worktree(worktree, |worktree| GitCall::Workflows { worktree })
    }

    fn workflow_files(&self, worktree: &Worktree) -> Result<WorkflowFiles, PortError> {
        self.in_worktree(worktree, |worktree| GitCall::WorkflowFiles { worktree })
    }

    fn diff_stat(&self, worktree: &Worktree) -> Result<String, PortError> {
        self.in_worktree(worktree, |worktree| GitCall::DiffStat { worktree })
    }

    fn branch_lines(&self, worktree: &Worktree) -> Result<Vec<FileLines>, PortError> {
        self.in_worktree(worktree, |worktree| GitCall::BranchLines { worktree })
    }

    fn moved_lines(&self, worktree: &Worktree) -> Result<Vec<MovedLines>, PortError> {
        self.in_worktree(worktree, |worktree| GitCall::MovedLines { worktree })
    }

    fn lines_between(
        &self,
        worktree: &Worktree,
        from: &CommitSha,
        to: &CommitSha,
    ) -> Result<Vec<FileLines>, PortError> {
        let (from, to) = (from.clone(), to.clone());
        self.in_worktree(worktree, |worktree| GitCall::LinesBetween {
            worktree,
            from,
            to,
        })
    }

    fn restore_saved(&self, worktree: &Worktree) -> Result<Option<CommitSha>, PortError> {
        self.in_worktree(worktree, |worktree| GitCall::RestoreSaved { worktree })
    }

    fn unused_save(
        &self,
        repo: &str,
        ticket: TicketId,
        head: Option<&CommitSha>,
    ) -> Result<Option<CommitSha>, PortError> {
        let repo = repo.to_string();
        let head = head.cloned();
        self.call(ticket, GitCall::UnusedSave { repo, head })
    }

    fn uncommitted(&self, worktree: &Worktree) -> Result<String, PortError> {
        self.in_worktree(worktree, |worktree| GitCall::Uncommitted { worktree })
    }

    fn worktree_diff(&self, worktree: &Worktree) -> Result<String, PortError> {
        self.in_worktree(worktree, |worktree| GitCall::WorktreeDiff { worktree })
    }

    fn on_main(&self, worktree: &Worktree, paths: &[String]) -> Result<Vec<String>, PortError> {
        let paths = paths.to_vec();
        self.in_worktree(worktree, |worktree| GitCall::OnMain { worktree, paths })
    }

    fn has_line(
        &self,
        worktree: &Worktree,
        commit: &CommitSha,
        path: &str,
        line: &str,
    ) -> Result<bool, PortError> {
        let (commit, path, line) = (commit.clone(), path.to_string(), line.to_string());
        self.in_worktree(worktree, |worktree| GitCall::HasLine {
            worktree,
            commit,
            path,
            line,
        })
    }

    fn main_holds(
        &self,
        worktree: &Worktree,
        path: &str,
        quotes: &[String],
    ) -> Result<bool, PortError> {
        let (path, quotes) = (path.to_string(), quotes.to_vec());
        self.in_worktree(worktree, |worktree| GitCall::MainHolds {
            worktree,
            path,
            quotes,
        })
    }

    fn base_holds(
        &self,
        worktree: &Worktree,
        commit: &CommitSha,
        path: &str,
        lines: &[u32],
        quotes: &[String],
    ) -> Result<bool, PortError> {
        let (commit, path) = (commit.clone(), path.to_string());
        let (lines, quotes) = (lines.to_vec(), quotes.to_vec());
        self.in_worktree(worktree, |worktree| GitCall::BaseHolds {
            worktree,
            commit,
            path,
            lines,
            quotes,
        })
    }

    fn main_dir(&self, worktree: &Worktree, dir: &str) -> Result<Vec<DirFile>, PortError> {
        let dir = dir.to_string();
        self.in_worktree(worktree, |worktree| GitCall::MainDir { worktree, dir })
    }

    fn dir_at(
        &self,
        worktree: &Worktree,
        commit: &CommitSha,
        dir: &str,
    ) -> Result<Vec<DirFile>, PortError> {
        let (commit, dir) = (commit.clone(), dir.to_string());
        self.in_worktree(worktree, |worktree| GitCall::DirAt {
            worktree,
            commit,
            dir,
        })
    }

    fn exists_on_base(&self, repo: &str, path: &str) -> Result<bool, PortError> {
        // The base branch is the same on every host: yardd reads it in its
        // own clone (`Lanes::exists_on_base`), never through a worker.
        Err(failed(format!(
            "{repo}: whether {path} is on the base branch is read in yardd's own clone, \
             not through {}'s worker",
            self.host
        )))
    }

    fn commit_on_base(&self, repo: &str, commit: &str) -> Result<bool, PortError> {
        // Main is read in yardd's clone: after fetching it contains every
        // commit on main, even when a worker's branch commit is absent here.
        self.home.commit_on_base(repo, commit)
    }

    fn ahead_of_main(&self, worktree: &Worktree) -> Result<bool, PortError> {
        self.in_worktree(worktree, |worktree| GitCall::AheadOfMain { worktree })
    }

    fn is_ancestor(
        &self,
        worktree: &Worktree,
        ancestor: &CommitSha,
        descendant: &CommitSha,
    ) -> Result<bool, PortError> {
        let (ancestor, descendant) = (ancestor.clone(), descendant.clone());
        self.in_worktree(worktree, |worktree| GitCall::IsAncestor {
            worktree,
            ancestor,
            descendant,
        })
    }

    fn remove_worktree(&self, repo: &str, ticket: TicketId) -> Result<Worktree, PortError> {
        let repo = repo.to_string();
        self.call(ticket, GitCall::RemoveWorktree { repo })
    }

    fn remove_scratch_checkout(&self, repo: &str, ticket: TicketId) -> Result<(), PortError> {
        let repo = repo.to_string();
        self.call(ticket, GitCall::RemoveScratchCheckout { repo })
    }

    fn scratch_checkout(
        &self,
        repo: &str,
        ticket: TicketId,
        commit: &CommitSha,
    ) -> Result<Option<Worktree>, PortError> {
        let (repo, commit) = (repo.to_string(), commit.clone());
        self.call(ticket, GitCall::ScratchCheckout { repo, commit })
    }

    fn clear_build(
        &self,
        repo: &str,
        ticket: TicketId,
        paths: Option<&[String]>,
    ) -> Result<Vec<crate::ports::git::ClearedPath>, PortError> {
        let repo = repo.to_string();
        let paths = paths.map(<[String]>::to_vec);
        self.call(ticket, GitCall::ClearBuild { repo, paths })
    }

    fn delete_branch(
        &self,
        repo: &str,
        ticket: TicketId,
        imported: Option<&str>,
    ) -> Result<String, PortError> {
        let repo = repo.to_string();
        let imported = imported.map(str::to_string);
        self.call(ticket, GitCall::DeleteBranch { repo, imported })
    }

    fn state(&self, repo: &str, ticket: TicketId) -> Result<Option<WorktreeState>, PortError> {
        let repo = repo.to_string();
        self.call(ticket, GitCall::State { repo })
    }

    fn save_closed(&self, repo: &str, ticket: TicketId) -> Result<Option<CommitSha>, PortError> {
        let repo = repo.to_string();
        self.call(ticket, GitCall::SaveClosed { repo })
    }

    fn delete_closed(&self, repo: &str, ticket: TicketId) -> Result<(), PortError> {
        let repo = repo.to_string();
        self.call(ticket, GitCall::DeleteClosed { repo })
    }

    fn closed_workflows(
        &self,
        repo: &str,
        ticket: TicketId,
    ) -> Result<Option<ClosedWorkflows>, PortError> {
        let repo = repo.to_string();
        self.call(ticket, GitCall::ClosedWorkflows { repo })
    }

    /// The worker hands a `bundle` call to its runner, which writes the
    /// bundle with the lane's token; it pushes nothing. The runner keeps the
    /// bundle and it comes back in parts (`bundle_part`): one reply holding
    /// it whole could pass the cap on a worker's line.
    fn park_bundle(
        &self,
        repo: &str,
        ticket: TicketId,
        outgoing: super::live::bundle::Outgoing,
    ) -> Result<Option<super::live::bundle::Bundled>, PortError> {
        use base64::Engine;
        use base64::engine::general_purpose::STANDARD;
        // The runner keeps one file per ticket, so one transfer at a time
        // per ticket: a second would replace the file or delete it under the
        // first.
        let transfer = transfer_lock(&self.host, ticket);
        let _transfer = transfer.lock().unwrap_or_else(|e| e.into_inner());
        let call = GitCall::Bundle {
            repo: repo.to_string(),
            outgoing,
            whole: true,
            entire: false,
            kept: true,
        };
        let Some(mut bundled) = self.call::<Option<super::live::bundle::Bundled>>(ticket, call)?
        else {
            return Ok(None);
        };
        let Some(bytes) = bundled.bytes.take() else {
            return Ok(Some(bundled));
        };
        let mut data = Vec::new();
        loop {
            let part: super::live::bundle::BundlePart = self.call(
                ticket,
                GitCall::BundlePart {
                    repo: repo.to_string(),
                    offset: data.len() as u64,
                },
            )?;
            let read = STANDARD
                .decode(&part.data)
                .map_err(|e| failed(format!("a part of {ticket}'s bundle: {e}")))?;
            let empty = read.is_empty();
            data.extend(read);
            if part.eof || empty || data.len() as u64 > bytes {
                break;
            }
        }
        if data.len() as u64 != bytes {
            return Err(failed(format!(
                "{ticket}'s bundle came to {} bytes in parts, not the {bytes} written",
                data.len()
            )));
        }
        bundled.bundle = Some(STANDARD.encode(data));
        Ok(Some(bundled))
    }

    /// The worker's runner writes the head as a bundle, which yardd fetches
    /// into its own clone; nothing is pushed. A bundle that leaves out the
    /// base branch is tried first; when yardd's clone lacks what it leaves
    /// out, the remote's heads are fetched into it and the same bundle is
    /// tried again, and only then does the whole history come instead.
    fn save_parked(
        &self,
        repo: &str,
        ticket: TicketId,
        commit: &CommitSha,
        branch: &str,
    ) -> Result<std::path::PathBuf, PortError> {
        let outgoing = Outgoing::Commit(commit.clone());
        let bundle = |entire| {
            let bundled = self.sent(repo, ticket, outgoing.clone(), entire)?;
            match bundled.commit == *commit {
                true => Ok(bundled),
                false => Err(failed(format!(
                    "{} sent {}, not {}",
                    self.host, bundled.commit.0, commit.0
                ))),
            }
        };
        self.take_in(repo, bundle, |bundled| {
            self.home.receive_parked(repo, ticket, branch, bundled)
        })
        .map(|(clone, _)| clone)
    }

    fn keep_refused_save(
        &self,
        repo: &str,
        ticket: TicketId,
        worktree: &Worktree,
    ) -> Result<CommitSha, PortError> {
        let bundle = |entire| self.sent(repo, ticket, Outgoing::Wip, entire);
        self.take_in(repo, bundle, |bundled| {
            self.home
                .receive_kept(repo, ticket, &worktree.branch, bundled)
        })
        .map(|(_, commit)| commit)
    }

    fn delete_parked(
        &self,
        repo: &str,
        branch: &str,
        commit: Option<&CommitSha>,
    ) -> Result<(), PortError> {
        self.home.delete_parked(repo, branch, commit)
    }
}
