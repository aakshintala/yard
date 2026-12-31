//! [`Git`] for [`LiveGit`].

use super::renumber::{RenumberFile, RenumberJournal};
use super::*;

/// Publish only a complete, synced guard, without replacing another caller's.
pub(super) fn publish_delete_guard(
    dir: &Path,
    guard: &Path,
    write: impl FnOnce(&mut File) -> std::io::Result<()>,
) -> std::io::Result<()> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let (temp, mut file) = loop {
        let temp = dir.join(format!(
            ".guard-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        match OpenOptions::new().write(true).create_new(true).open(&temp) {
            Ok(file) => break (temp, file),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    };
    let result =
        write(&mut file)
            .and_then(|()| file.sync_all())
            .and_then(|()| match fs::hard_link(&temp, guard) {
                Ok(()) => Ok(()),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
                Err(error) => Err(error),
            });
    let _ = fs::remove_file(&temp);
    result
}

impl LiveGit {
    /// Keep the first inspected tip across retries, including a lost reply.
    /// A later tip must never become the implicit target of another delete.
    fn delete_remote_ref(
        &self,
        clone: &Path,
        repo: &Path,
        ticket: TicketId,
        kind: &str,
        reference: &str,
    ) -> Result<(), PortError> {
        let dir = self.clones.join(".yard-deletes").join(repo);
        let guard = dir.join(format!("{ticket}-{kind}"));
        let io_error =
            |error: std::io::Error| failed(format!("delete guard for {reference}: {error}"));
        let read_remote = || -> Result<Option<String>, PortError> {
            let listed = self.git(clone, &["ls-remote", REMOTE, reference])?;
            Ok(listed
                .lines()
                .filter_map(|line| line.split_once('\t'))
                .find(|(_, name)| *name == reference)
                .map(|(sha, _)| sha.to_string()))
        };
        let clear_guard = || -> Result<(), PortError> {
            match fs::remove_file(&guard) {
                Ok(()) => Ok(()),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(error) => Err(io_error(error)),
            }
        };
        let Some(current) = read_remote()? else {
            return clear_guard();
        };
        fs::create_dir_all(&dir).map_err(io_error)?;
        let record = format!("{reference}\n{current}\n");
        publish_delete_guard(&dir, &guard, |file| {
            use std::io::Write;
            file.write_all(record.as_bytes())
        })
        .map_err(io_error)?;
        let recorded = fs::read_to_string(&guard).map_err(io_error)?;
        let mut lines = recorded.lines();
        let (Some(old_ref), Some(old)) = (lines.next(), lines.next()) else {
            return Err(failed(format!("invalid delete guard for {reference}")));
        };
        if old_ref != reference {
            return Err(failed(format!("invalid delete guard for {reference}")));
        }
        let moved = |sha: &str| PortError::HeadMoved {
            port: "git",
            message: format!("{reference} moved to {sha}; it was not deleted"),
        };
        if old != current {
            return Err(moved(&current));
        }
        let lease = format!("--force-with-lease={reference}:{old}");
        let refspec = format!(":{reference}");
        if let Err(error) = self.git(clone, &["push", "--quiet", &lease, REMOTE, &refspec]) {
            return match read_remote()? {
                None => clear_guard(),
                Some(now) if now != old => Err(moved(&now)),
                Some(_) => Err(error),
            };
        }
        clear_guard()
    }
}

impl LiveGit {
    /// Whether `head` holds `commit` in its history, asked of `repo`'s clone:
    /// no ticket or worktree is needed. A commit the clone lacks is fetched
    /// by its own name.
    pub(crate) fn clone_holds(
        &self,
        repo: &str,
        commit: &CommitSha,
        head: &CommitSha,
    ) -> Result<bool, PortError> {
        for sha in [commit, head] {
            if sha.0.is_empty() || !sha.0.chars().all(|c| c.is_ascii_hexdigit()) {
                return Ok(false);
            }
        }
        let relative = repo_path(repo)?;
        let clone = self.clones.join(&relative);
        {
            // A fetch writes the shared clone: queue behind lanes.
            let _clone = self.lock_clone(&relative)?;
            for sha in [head, commit] {
                let probe = format!("{}^{{commit}}", sha.0);
                if self.run(&clone, &["cat-file", "-e", &probe])?.code != Some(0) {
                    self.git(&clone, &["fetch", "--quiet", REMOTE, &sha.0])?;
                }
            }
        }
        self.contains(&clone, &commit.0, &head.0)
    }
}

impl Git for LiveGit {
    fn fetch_named_saved(&self, worktree: &Worktree, body: &str) -> Result<Vec<String>, PortError> {
        let refs = super::super::named_saved_refs(body);
        if refs.is_empty() {
            return Ok(Vec::new());
        }
        let _clone = self.lock_clone_of(worktree)?;
        let path = &worktree.path;
        let mut missing = Vec::new();
        for reference in refs {
            let listed = self.git(path, &["ls-remote", REMOTE, &reference])?;
            if !listed.lines().any(|line| {
                line.split_once('\t')
                    .is_some_and(|(_, name)| name == reference)
            }) {
                missing.push(reference);
                continue;
            }
            let refspec = format!("+{reference}:{reference}");
            if let Err(error) = self.git(path, &["fetch", "--quiet", "--no-tags", REMOTE, &refspec])
            {
                // A close's expiry can delete the ref between listing and fetch.
                let listed = self.git(path, &["ls-remote", REMOTE, &reference])?;
                if listed.lines().any(|line| {
                    line.split_once('\t')
                        .is_some_and(|(_, name)| name == reference)
                }) {
                    return Err(error);
                }
                missing.push(reference);
            }
        }
        Ok(missing)
    }
    fn park_bundle(
        &self,
        repo: &str,
        ticket: TicketId,
        outgoing: bundle::Outgoing,
    ) -> Result<Option<bundle::Bundled>, PortError> {
        self.bundle_with(repo, ticket, outgoing, true, false)
    }

    fn save_parked(
        &self,
        repo: &str,
        _ticket: TicketId,
        commit: &CommitSha,
        branch: &str,
    ) -> Result<PathBuf, PortError> {
        self.keep_parked(repo, commit, branch)
    }

    fn keep_refused_save(
        &self,
        _repo: &str,
        _ticket: TicketId,
        worktree: &Worktree,
    ) -> Result<CommitSha, PortError> {
        // A lane on yardd's own host shares the objects of yardd's clone.
        let commit = self.wip_commit(worktree)?;
        let _clone = self.lock_clone_of(worktree)?;
        let name = kept_ref(&worktree.branch);
        self.git(&worktree.path, &["update-ref", &name, &commit.0])?;
        Ok(commit)
    }

    fn delete_parked(
        &self,
        repo: &str,
        branch: &str,
        commit: Option<&CommitSha>,
    ) -> Result<(), PortError> {
        self.drop_parked(repo, branch, commit)
    }

    fn worktree(&self, repo: &str, ticket: TicketId) -> Result<Worktree, PortError> {
        self.make_worktree(repo, ticket, true)
    }

    fn fresh_worktree(&self, repo: &str, ticket: TicketId) -> Result<Worktree, PortError> {
        self.make_worktree(repo, ticket, false)
    }

    fn job_worktree_path(&self, repo: &str, job: i64) -> Result<PathBuf, PortError> {
        Ok(self.job_located(&repo_path(repo)?, job).path)
    }

    fn job_worktree(&self, repo: &str, job: i64, base: &str) -> Result<Worktree, PortError> {
        self.make_job_worktree(repo, job, base)
    }

    fn push_job(
        &self,
        repo: &str,
        job: i64,
        base: &str,
        message: &str,
    ) -> Result<crate::ports::git::JobPush, PortError> {
        self.push_job_branch(repo, job, base, message)
    }

    fn remove_job_worktree(&self, repo: &str, job: i64) -> Result<(), PortError> {
        self.drop_job_worktree(repo, job)
    }

    fn worktree_on(
        &self,
        repo: &str,
        ticket: TicketId,
        branch: &str,
    ) -> Result<Option<Worktree>, PortError> {
        let relative = repo_path(repo)?;
        let clone = self.clones.join(&relative);
        let located = self.located(&relative, ticket);
        if located.path.exists() {
            self.repair_index(&located.path)?;
        }
        let local = format!("refs/heads/{}", located.branch);
        {
            let _clone = self.lock_clone(&relative)?;
            // Ask the remote itself: a fetch without pruning keeps the
            // tracking ref of a branch deleted there, and a local branch or
            // worktree says nothing about whether origin still has it.
            let heads = format!("refs/heads/{branch}");
            if self
                .git(&clone, &["ls-remote", "--heads", REMOTE, &heads])?
                .is_empty()
            {
                return Ok(None);
            }
            self.git(&clone, &["fetch", "--quiet", REMOTE])?;
            let start = format!("{REMOTE}/{branch}");
            if !self.exists(&clone, &local)? {
                // The branch is made here, tracking the remote one, so the
                // add below checks it out as it is.
                self.git(&clone, &["branch", "--track", &located.branch, &start])?;
            } else if !self.contains(&clone, &start, &local)?
                && self.contains(&clone, &local, &start)?
            {
                // The ticket's branch holds nothing the remote branch lacks,
                // and the remote has moved on: a conflict was repaired there,
                // or someone pushed. Take what is there, so a claim that
                // parked on a conflict meets the repair, not the same
                // conflict again.
                if located.path.exists() {
                    self.git(&located.path, &["merge", "--ff-only", "--quiet", &start])?;
                } else {
                    // A worktree lost in a crash leaves an entry that holds
                    // the branch.
                    self.git(&clone, &["worktree", "prune"])?;
                    self.git(&clone, &["branch", "--force", &located.branch, &start])?;
                }
            }
        }
        self.worktree(repo, ticket).map(Some)
    }

    fn scratch_checkout(
        &self,
        repo: &str,
        ticket: TicketId,
        commit: &CommitSha,
    ) -> Result<Option<Worktree>, PortError> {
        let relative = repo_path(repo)?;
        let clone = self.clones.join(&relative);
        let located = self.scratch_located(&relative, ticket);
        let path = &located.path;
        let _clone = self.lock_clone(&relative)?;
        // An entry a crash left blocks `add`.
        self.git(&clone, &["worktree", "prune"])?;
        self.git(&clone, &["fetch", "--quiet", REMOTE])
            .map_err(|error| {
                failed(format!(
                    "cannot fetch {repo} before scratch checkout: {error}"
                ))
            })?;
        let spec = format!("{}^{{commit}}", commit.0);
        if !self.run(&clone, &["cat-file", "-e", &spec])?.success {
            return Ok(None);
        }
        let metadata = match fs::symlink_metadata(path) {
            Ok(metadata) => Some(metadata),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => {
                return Err(failed(format!(
                    "cannot inspect {}: {error}",
                    path.display()
                )));
            }
        };
        if metadata.as_ref().is_some_and(|m| m.is_dir()) && self.registered(&clone, path)? {
            // Ours alone: put at the commit, whatever an earlier check left.
            self.git(
                path,
                &["checkout", "--quiet", "--force", "--detach", &commit.0],
            )?;
            self.git(path, &["clean", "--quiet", "-f", "-f", "-d"])?;
        } else {
            if let Some(metadata) = metadata {
                let removed = if metadata.is_dir() {
                    fs::remove_dir_all(path)
                } else {
                    fs::remove_file(path)
                };
                removed.map_err(|error| {
                    failed(format!("cannot remove {}: {error}", path.display()))
                })?;
            }
            let add: [&OsStr; 6] = [
                "worktree".as_ref(),
                "add".as_ref(),
                "--quiet".as_ref(),
                "--detach".as_ref(),
                path.as_os_str(),
                commit.0.as_ref(),
            ];
            let added = self.run(&clone, &add)?;
            if !added.success {
                return Err(added.failure(&add));
            }
        }
        Ok(Some(located))
    }

    fn locate(
        &self,
        repo: &str,
        ticket: TicketId,
        recorded: &Worktree,
        branch: Option<&str>,
        start: &Start,
    ) -> Result<Located, PortError> {
        let relative = repo_path(repo)?;
        let clone = self.clones.join(&relative);
        let usable = |path: &Path| -> Result<bool, PortError> {
            Ok(path.is_dir()
                && self.inside_root(path).unwrap_or(false)
                && self.registered(&clone, path)?)
        };
        if usable(&recorded.path)? {
            self.repair_index(&recorded.path)?;
            return Ok(Located::Here);
        }
        let located = self.located(&relative, ticket);
        if usable(&located.path)? {
            self.repair_index(&located.path)?;
            // An earlier call made it, and its pass ended before recording it.
            self.set_credentials(&relative, &clone, &located.path)?;
            let commit = self.head(&located.path)?;
            return Ok(Located::Rerooted {
                worktree: located,
                commit,
            });
        }
        let remote = branch.unwrap_or(&located.branch).to_string();
        let heads = format!("refs/heads/{remote}");
        let wip = wip_ref(&located.branch);
        let _clone = self.lock_clone(&relative)?;
        let listed = self.git(&clone, &["ls-remote", REMOTE, &heads, &wip])?;
        // A pattern matches a ref's tail: keep the two refs themselves.
        let found: Vec<&str> = listed
            .lines()
            .filter_map(|line| line.split_once('\t').map(|(_, name)| name))
            .filter(|name| *name == heads || *name == wip)
            .collect();
        // A clone does not bring the wip ref: fetch each by name.
        let fetch = |name: &str, local: String| -> Result<Option<String>, PortError> {
            if !found.contains(&name) {
                return Ok(None);
            }
            let refspec = format!("+{name}:{local}");
            self.git(&clone, &["fetch", "--quiet", REMOTE, &refspec])?;
            Ok(Some(local))
        };
        let pushed = fetch(&heads, format!("refs/remotes/{REMOTE}/{remote}"))?;
        let local = format!("refs/heads/{}", located.branch);
        // A save the start is not built on, kept for the next job all the same.
        let mut aside = None;
        let from = match start {
            Start::Wip | Start::Kept(_) => {
                let saved = match start {
                    // Refused by the remote, so the wip ref there is older.
                    Start::Kept(commit) => {
                        if !self.exists(&clone, &commit.0)? {
                            return Err(failed(format!(
                                "{repo}: the kept save {} is not on this host",
                                commit.0
                            )));
                        }
                        Some(commit.0.clone())
                    }
                    _ => fetch(&wip, wip.clone())?,
                };
                match (pushed, saved) {
                    (None, None) => None,
                    (Some(start), None) | (None, Some(start)) => Some(start),
                    (Some(pushed), Some(saved)) => {
                        let start = self.saved_or_branch(&clone, &pushed, &saved)?;
                        // A merge of main moves the branch past the commit a
                        // save was made on, and the save is no descendant of
                        // the pushed head then: its change still applies to
                        // it (`restore_saved`), so it is kept, not dropped
                        // before a job can have it.
                        if start == pushed
                            && self.is_save(&clone, &saved)?
                            && self.contains(&clone, &format!("{saved}^"), &pushed)?
                        {
                            aside = Some(
                                self.git(&clone, &["rev-parse", &format!("{saved}^{{commit}}")])?,
                            );
                        }
                        Some(start)
                    }
                }
            }
            Start::Branch | Start::Base => pushed,
            Start::Commit(commit) => {
                // The wip ref moves with every save, one the record never
                // saw included: the recorded commit is read by itself, from
                // the wip ref when that still holds it, else by its name.
                let _ = fetch(&wip, wip.clone())?;
                if !self.exists(&clone, &commit.0)? {
                    self.git(&clone, &["fetch", "--quiet", REMOTE, &commit.0])?;
                }
                Some(commit.0.clone())
            }
        };
        let Some(from) = from else {
            // A move that gave up all work leaves the local branch no start
            // to be reset to: drop it, so the caller's fresh worktree starts
            // from the base and not from the commits given up.
            if *start == Start::Base && self.exists(&clone, &local)? {
                self.git(&clone, &["worktree", "prune"])?;
                self.git(&clone, &["update-ref", "-d", &local])?;
            }
            return Ok(Located::Missing);
        };
        let from = self.git(&clone, &["rev-parse", &format!("{from}^{{commit}}")])?;
        // Saved uncommitted work starts from its parent, clean: its files
        // are laid over only when a job starts (`restore_saved`). A step of
        // yardd's runs git here first, and a merge of main refuses to run
        // over changes (parks.md section 3, t-747).
        let (from, over) = match self.is_save(&clone, &from)? {
            true => (
                self.git(&clone, &["rev-parse", &format!("{from}^")])?,
                Some(from),
            ),
            false => (from, aside),
        };
        let staging = restoring(&located.path);
        self.git(&clone, &["worktree", "prune"])?;
        self.clear_staging(&clone, &staging)?;
        // A local branch that already holds the start keeps what it has, unless
        // a move gave work up: the local-only commits it holds are that work,
        // and the branch starts at the start the move named.
        // `update-ref`, not `branch --force`, which refuses a branch that a
        // worktree of this clone, left at the old root, still has checked out.
        if !matches!(start, Start::Wip | Start::Kept(_))
            || !self.exists(&clone, &local)?
            || !self.contains(&clone, &from, &local)?
        {
            self.git(&clone, &["update-ref", &local, &from])?;
        }
        if remote != located.branch {
            let key = |name: &str| format!("branch.{}.{name}", located.branch);
            self.git(&clone, &["config", &key("remote"), REMOTE])?;
            self.git(&clone, &["config", &key("merge"), &heads])?;
        }
        if let Some(parent) = located.path.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| failed(format!("{}: {error}", parent.display())))?;
        }
        // A worktree that keeps a save is made beside its path, with the
        // note of the save in its git dir, and moved into place once both
        // are there: a crash never leaves the real path usable without the
        // note. `--force`: the branch may still be checked out at the old
        // root of this clone, which is not this one's to remove.
        let dir = if over.is_some() {
            &staging
        } else {
            &located.path
        };
        let add = [
            "worktree".as_ref(),
            "add".as_ref(),
            "--force".as_ref(),
            "--quiet".as_ref(),
            dir.as_os_str(),
            located.branch.as_ref(),
        ];
        self.git::<&OsStr>(&clone, &add)?;
        if let Some(save) = over {
            let kept = self.kept_save(dir)?;
            fs::write(&kept, format!("{save}\n"))
                .map_err(|error| failed(format!("{}: {error}", kept.display())))?;
            self.move_into_place(&clone, dir, &located.path)?;
        }
        // The lock is held: set the clone's extension here, the rest in the worktree.
        self.git(&clone, &["config", "extensions.worktreeConfig", "true"])?;
        self.set_worktree_credentials(&located.path)?;
        let commit = self.head(&located.path)?;
        Ok(Located::Rerooted {
            worktree: located,
            commit,
        })
    }

    fn restore_saved(&self, worktree: &Worktree) -> Result<Option<CommitSha>, PortError> {
        let path = &worktree.path;
        let Some((kept, save)) = self.pending_save(path)? else {
            return Ok(None);
        };
        // During a repair the new automatic merge, not HEAD, is the target.
        let onto = if self.saved_baseline(path, &save)?.is_some()
            && let Some(tree) = self.blob_named(path, "AUTO_MERGE")?
            && self.blob_named(path, "MERGE_HEAD")?.is_some()
        {
            self.tree_commit(path, &tree)?
        } else {
            "HEAD".to_string()
        };
        let tree = self.merge_save(path, &onto, &save)?;
        // A repair keeps the index its job resolves. Marked saves already
        // carry the job's changes onto AUTO_MERGE; older saves use the
        // conservative beside-file restore.
        let merging = self
            .run(path, &["rev-parse", "--verify", "--quiet", "MERGE_HEAD"])?
            .success;
        if merging {
            self.lay_beside_merge(path, &tree, &save)?;
            fs::remove_file(&kept)
                .map_err(|error| failed(format!("{}: {error}", kept.display())))?;
            return Ok(Some(CommitSha(save)));
        }
        // A stop after the files were laid and before the note was removed
        // leaves them in the worktree, and `read-tree` refuses to lay them
        // again: a worktree that already holds the tree is not laid over.
        let status = self.git(path, &["status", "--porcelain", "--untracked-files=all"])?;
        let laid = match status.is_empty() {
            true => false,
            false => {
                let files = self.snapshot(path, WIP_SUBJECT)?;
                self.git(path, &["rev-parse", &format!("{}^{{tree}}", files.0)])? == tree
            }
        };
        if !laid {
            self.git(path, &["read-tree", "-m", "-u", "HEAD", &tree])?;
        }
        self.git(path, &["reset", "--quiet"])?;
        fs::remove_file(&kept).map_err(|error| failed(format!("{}: {error}", kept.display())))?;
        Ok(Some(CommitSha(save)))
    }

    fn unused_save(
        &self,
        repo: &str,
        ticket: TicketId,
        head: Option<&CommitSha>,
    ) -> Result<Option<CommitSha>, PortError> {
        let relative = repo_path(repo)?;
        let clone = self.clones.join(&relative);
        let _clone = self.lock_clone(&relative)?;
        let wip = wip_ref(&self.located(&relative, ticket).branch);
        if self.git(&clone, &["ls-remote", REMOTE, &wip])?.is_empty() {
            return Ok(None);
        }
        let refspec = format!("+{wip}:{wip}");
        self.git(&clone, &["fetch", "--quiet", REMOTE, &refspec])?;
        let save = self.git(&clone, &["rev-parse", &format!("{wip}^{{commit}}")])?;
        if !self.is_save(&clone, &save)? {
            return Ok(None);
        }
        // A head this clone does not hold cannot hold the save either.
        let held = match head {
            Some(head) => {
                let args = ["merge-base", "--is-ancestor", &save, &head.0];
                self.run(&clone, &args)?.code == Some(0)
            }
            None => false,
        };
        Ok((!held).then_some(CommitSha(save)))
    }

    fn set_aside_saved_copies(&self, worktree: &Worktree) -> Result<(), PortError> {
        self.set_aside_beside(&worktree.path)
    }

    fn changed(&self, worktree: &Worktree) -> Result<bool, PortError> {
        let status = self.git(&worktree.path, &["status", "--porcelain"])?;
        Ok(!status.trim().is_empty())
    }

    fn commit(&self, worktree: &Worktree, message: &str) -> Result<CommitSha, PortError> {
        let path = &worktree.path;
        self.git(path, &["add", "--all"])?;
        if self
            .run(path, &["diff", "--cached", "--quiet", "--exit-code"])?
            .success
        {
            return Err(failed(format!("{NOTHING_TO_COMMIT} in {}", path.display())));
        }
        self.git(path, &["commit", "--quiet", "-m", message])?;
        self.head(path)
    }

    fn commit_patch(
        &self,
        worktree: &Worktree,
        patch: &str,
        message: &str,
    ) -> Result<PatchCommit, PortError> {
        self.apply_commit(worktree, patch, message)
    }

    fn current_head(&self, worktree: &Worktree) -> Result<CommitSha, PortError> {
        self.head(&worktree.path)
    }

    fn wip_tree(&self, worktree: &Worktree) -> Result<String, PortError> {
        let commit = self.wip_commit(worktree)?;
        self.tree(worktree, &commit)
    }

    fn save_wip(&self, worktree: &Worktree) -> Result<CommitSha, PortError> {
        let commit = self.wip_commit(worktree)?;
        let _clone = self.lock_clone_of(worktree)?;
        // Forced: a save of uncommitted work is replaced by the next one.
        let refspec = format!("+{}:{}", commit.0, wip_ref(&worktree.branch));
        self.git(&worktree.path, &["push", "--quiet", REMOTE, &refspec])?;
        Ok(commit)
    }

    fn push(
        &self,
        worktree: &Worktree,
        own_last_push: Option<&CommitSha>,
    ) -> Result<CommitSha, PortError> {
        let head = self.head(&worktree.path)?;
        self.push_commit(worktree, &head, own_last_push)
    }

    fn move_branch(
        &self,
        worktree: &Worktree,
        from: &CommitSha,
        to: &CommitSha,
    ) -> Result<(), PortError> {
        let _clone = self.lock_clone_of(worktree)?;
        self.update_branch(worktree, from, to)
    }

    fn push_empty(&self, worktree: &Worktree, on: &CommitSha) -> Result<EmptyPush, PortError> {
        self.push_empty_commit(worktree, on)
    }

    fn conflicts_with_main(
        &self,
        worktree: &Worktree,
        commit: &CommitSha,
    ) -> Result<bool, PortError> {
        let path = &worktree.path;
        let _clone = self.lock_clone_of(worktree)?;
        self.git(path, &["fetch", "--quiet", REMOTE, &self.main])?;
        let main = CommitSha(format!("refs/remotes/{REMOTE}/{}", self.main));
        Ok(!self
            .merge_tree(worktree, commit, &main)?
            .conflicted
            .is_empty())
    }

    fn merge_main(&self, worktree: &Worktree) -> Result<MergeMain, PortError> {
        let path = &worktree.path;
        {
            let _clone = self.lock_clone_of(worktree)?;
            self.git(path, &["fetch", "--quiet", REMOTE, &self.main])?;
        }
        if let Some((work, before)) = self.unfinished_over_work(path)? {
            return self.finish_over_work(worktree, &work, &before);
        }
        // A parked repair can leave its merge open when its work could not
        // be saved. Resume it without touching either the index or its files.
        // Paths are deliberately empty: even a resolved generated file can
        // contain unsaved work, so it must not be taken from main again.
        let args = ["rev-parse", "--verify", "--quiet", "MERGE_HEAD"];
        let merging = self.run(path, &args)?;
        match merging.code {
            Some(0) => {
                return Ok(MergeMain::Conflict {
                    main: CommitSha(merging.stdout.trim().to_string()),
                    paths: Vec::new(),
                });
            }
            Some(1) => {}
            _ => return Err(merging.failure(&args)),
        }
        match self.merge_fetched(path) {
            Err(blocked @ PortError::MergeBlocked { .. }) => {
                self.merge_over_work(worktree, blocked)
            }
            merged => merged,
        }
    }

    fn take_main(&self, worktree: &Worktree, paths: &[String]) -> Result<(), PortError> {
        if paths.is_empty() {
            return Ok(());
        }
        let path = &worktree.path;
        // Pathspecs as written: a generated file named `[a].txt` is that
        // file, not a class.
        let with = |args: &[&str], paths: &[&String]| -> Vec<String> {
            let mut all = vec!["--literal-pathspecs".to_string()];
            all.extend(args.iter().map(|arg| arg.to_string()));
            all.extend(paths.iter().map(|path| path.to_string()));
            all
        };
        let every: Vec<&String> = paths.iter().collect();
        let listed = self.git(
            path,
            &with(
                &["ls-tree", "-r", "-z", "--name-only", "MERGE_HEAD", "--"],
                &every,
            ),
        )?;
        let on_main: Vec<&str> = listed.split('\0').filter(|path| !path.is_empty()).collect();
        let (present, gone): (Vec<&String>, Vec<&String>) = paths
            .iter()
            .partition(|path| on_main.contains(&path.as_str()));
        if !present.is_empty() {
            self.git(path, &with(&["checkout", "MERGE_HEAD", "--"], &present))?;
        }
        if !gone.is_empty() {
            self.git(
                path,
                &with(
                    &["rm", "--quiet", "--force", "--ignore-unmatch", "--"],
                    &gone,
                ),
            )?;
        }
        Ok(())
    }

    fn renumber_migrations(
        &self,
        worktree: &Worktree,
        rule: &Migrations,
        merge: &CommitSha,
    ) -> Result<Option<Renumbered>, PortError> {
        let path = &worktree.path;
        let head = self.head(path)?;
        let journal = self.renumber_record(path)?;
        if journal.exists() {
            let record: RenumberJournal =
                serde_json::from_slice(&fs::read(&journal).map_err(|e| failed(e.to_string()))?)
                    .map_err(|e| failed(format!("read renumber record: {e}")))?;
            if head == record.head {
                self.restore_renumber(path, &record)?;
                return self.apply_renumber(path, merge, record);
            }
            let mut landed = true;
            for file in &record.files {
                if self.renumber_blob(path, &format!("{}:{}", head.0, file.path))? != file.planned {
                    landed = false;
                    break;
                }
            }
            fs::remove_file(&journal).map_err(|e| failed(e.to_string()))?;
            if landed {
                return Ok(Some(Renumbered {
                    commit: head,
                    renumbers: record.renumbers,
                }));
            }
        }
        let parents = self.parents(worktree, merge)?;
        let [_, first_main] = &parents[..] else {
            return Ok(None);
        };
        // A validated repair can merge main again above the first merge.
        // Use the newest such merge's main, without rewriting the job's
        // merge commits when the renumber is recorded.
        let mut main = None;
        let mut at = head.clone();
        while at != *merge {
            match &self.parents(worktree, &at)?[..] {
                [first, second] => {
                    main.get_or_insert_with(|| second.clone());
                    at = first.clone();
                }
                [first] => at = first.clone(),
                _ => return Ok(None),
            }
        }
        let main = main.unwrap_or_else(|| first_main.clone());
        if self.changed(worktree)? {
            return Ok(None);
        }
        let dir = rule.dir.trim_matches('/');
        // The entries of the directory at `commit`, by name.
        let entries = |commit: &CommitSha| -> Result<Vec<String>, PortError> {
            let spec = format!("{dir}/");
            let args = [
                "ls-tree",
                "-z",
                "--name-only",
                commit.0.as_str(),
                "--",
                &spec,
            ];
            let listed = self.run(path, &args)?;
            if !listed.success {
                return Err(listed.failure(&args));
            }
            Ok(listed
                .stdout
                .split('\0')
                .filter_map(|entry| entry.strip_prefix(spec.as_str()))
                .filter(|name| !name.is_empty())
                .map(str::to_string)
                .collect())
        };
        let renames = match migrations::plan(&entries(&main)?, &entries(&head)?, rule.version) {
            Ok(renames) if !renames.is_empty() => renames,
            _ => return Ok(None),
        };
        let stems: Vec<(&str, String)> = renames
            .iter()
            .map(|(from, to)| (migrations::stem(from), migrations::stem(to).to_string()))
            .collect();
        let versions: Vec<&str> = renames
            .iter()
            .filter_map(|(from, _)| migrations::version(from))
            .collect();
        // Every tracked file naming a stem or a version, text or not: one
        // that is not text cannot be rewritten, and the renumber is left
        // undone.
        let mut args = vec!["grep", "-z", "-l", "-F"];
        for (from, _) in &stems {
            args.extend(["-e", from]);
        }
        for version in &versions {
            args.extend(["-e", version]);
        }
        let grep = self.run(path, &args)?;
        if !grep.success && grep.code != Some(1) {
            return Err(grep.failure(&args));
        }
        let pairs: Vec<(&str, &str)> = stems
            .iter()
            .map(|(from, to)| (*from, to.as_str()))
            .collect();
        let in_dir = format!("{dir}/");
        let mut rewrites = Vec::new();
        for file in grep.stdout.split('\0').filter(|file| !file.is_empty()) {
            let Ok(text) = fs::read_to_string(path.join(file)) else {
                return Ok(None);
            };
            let (replaced, used) = migrations::replace(&text, &pairs);
            // A migration's own text is what it does: a name in it may be
            // data, not a reference, so it is not rewritten, and a mention
            // is no mechanical renumber. Nor is a version named alone.
            if (file.starts_with(&in_dir) && !used.is_empty())
                || migrations::names_version(&replaced, &versions)
            {
                return Ok(None);
            }
            if !used.is_empty() {
                rewrites.push((file.to_string(), replaced, used));
            }
        }
        // Where a renamed file ends up, so the event names it as it is now.
        let moved = |file: &str| -> String {
            renames
                .iter()
                .find_map(|(from, to)| {
                    let old = format!("{dir}/{from}");
                    file.strip_prefix(&old)
                        .filter(|rest| rest.is_empty() || rest.starts_with('/'))
                        .map(|rest| format!("{dir}/{to}{rest}"))
                })
                .unwrap_or_else(|| file.to_string())
        };
        // The renamed file is a file changed, then the files that named it.
        let mut renumbers: Vec<Renumber> = renames
            .iter()
            .map(|(from, to)| Renumber {
                from: from.clone(),
                to: to.clone(),
                files: vec![format!("{dir}/{to}")],
            })
            .collect();
        for (file, _, used) in &rewrites {
            for index in used {
                renumbers[*index].files.push(moved(file));
            }
        }
        let moves: Vec<_> = renames
            .iter()
            .map(|(from, to)| (format!("{dir}/{from}"), format!("{dir}/{to}")))
            .collect();
        let mut files = std::collections::BTreeMap::new();
        for (file, text, _) in &rewrites {
            files.insert(
                file.clone(),
                RenumberFile {
                    path: file.clone(),
                    original: self.renumber_blob(path, &format!("{}:{file}", head.0))?,
                    planned: Some(self.renumber_hash(path, text.as_bytes())?),
                },
            );
        }
        let mut leaf_moves = Vec::new();
        for (from, to) in &moves {
            // Expand migration directories to leaf paths; recovery never
            // removes a directory which could contain unrelated work.
            let listed = self.git(
                path,
                &["ls-tree", "-r", "-z", "--name-only", &head.0, "--", from],
            )?;
            for old in listed.split('\0').filter(|p| !p.is_empty()) {
                let new = format!("{to}{}", &old[from.len()..]);
                let original = self.renumber_blob(path, &format!("{}:{old}", head.0))?;
                let planned = files
                    .get(old)
                    .map(|f| f.planned.clone())
                    .unwrap_or_else(|| original.clone());
                files.insert(
                    old.to_string(),
                    RenumberFile {
                        path: old.to_string(),
                        original,
                        planned: None,
                    },
                );
                if path.join(&new).exists() {
                    return Err(failed(format!(
                        "renumber destination already exists: {new}"
                    )));
                }
                leaf_moves.push((old.to_string(), new.clone()));
                files.insert(
                    new.clone(),
                    RenumberFile {
                        path: new,
                        original: None,
                        planned,
                    },
                );
            }
        }
        for file in files.values().filter(|f| f.original.is_some()) {
            if !fs::symlink_metadata(path.join(&file.path)).is_ok_and(|m| m.is_file()) {
                return Ok(None);
            }
        }
        let record = RenumberJournal {
            head,
            rewrites: rewrites
                .into_iter()
                .map(|(file, text, _)| (file, text))
                .collect(),
            moves: leaf_moves,
            renumbers,
            files: files.into_values().collect(),
        };
        let bytes = serde_json::to_vec(&record).map_err(|e| failed(e.to_string()))?;
        let temp = journal.with_extension("tmp");
        {
            use std::io::Write;
            let mut file = File::create(&temp).map_err(|e| failed(e.to_string()))?;
            file.write_all(&bytes)
                .and_then(|()| file.sync_all())
                .map_err(|e| failed(e.to_string()))?;
        }
        fs::rename(&temp, &journal).map_err(|e| failed(e.to_string()))?;
        self.apply_renumber(path, merge, record)
    }

    fn abort_merge(&self, worktree: &Worktree) -> Result<(), PortError> {
        let path = &worktree.path;
        let merging = ["rev-parse", "-q", "--verify", "MERGE_HEAD"];
        if self.run(path, &merging)?.success {
            self.git(path, &["merge", "--abort"])?;
        }
        Ok(())
    }

    fn undo_renumber(
        &self,
        worktree: &Worktree,
        head: &CommitSha,
    ) -> Result<Option<CommitSha>, PortError> {
        let path = &worktree.path;
        let message = self.git(path, &["log", "-1", "--format=%B", head.0.as_str()])?;
        if message.trim_end() != RENUMBER_MESSAGE {
            return Ok(None);
        }
        let parents = self.git(path, &["log", "-1", "--format=%P", head.0.as_str()])?;
        let mut parents = parents.split_whitespace();
        let (Some(parent), None) = (parents.next(), parents.next()) else {
            return Ok(None);
        };
        let parent = CommitSha(parent.to_string());
        self.reset(worktree, &parent)?;
        Ok(Some(parent))
    }

    fn reset(&self, worktree: &Worktree, to: &CommitSha) -> Result<(), PortError> {
        self.git(
            &worktree.path,
            &["reset", "--quiet", "--hard", to.0.as_str()],
        )?;
        Ok(())
    }

    fn reset_keep(&self, worktree: &Worktree, to: &CommitSha) -> Result<(), PortError> {
        self.git(
            &worktree.path,
            &["reset", "--quiet", "--keep", to.0.as_str()],
        )?;
        Ok(())
    }

    fn stray_paths(&self, worktree: &Worktree) -> Result<Vec<String>, PortError> {
        self.stray_paths_in(worktree)
    }

    fn differ_from(
        &self,
        worktree: &Worktree,
        commit: &CommitSha,
    ) -> Result<Vec<String>, PortError> {
        self.differ_from_in(worktree, commit)
    }

    fn discard_strays(
        &self,
        worktree: &Worktree,
        to: &CommitSha,
    ) -> Result<Vec<String>, PortError> {
        self.discard_strays_in(worktree, to)
    }

    fn tree(&self, worktree: &Worktree, commit: &CommitSha) -> Result<String, PortError> {
        let tree = format!("{}^{{tree}}", commit.0);
        let line = self.git(&worktree.path, &["rev-parse", "--verify", &tree])?;
        Ok(line.trim().to_string())
    }

    fn saved_head(&self, worktree: &Worktree) -> Result<Option<CommitSha>, PortError> {
        let reference = wip_ref(&worktree.branch);
        let listed = self.git(&worktree.path, &["ls-remote", REMOTE, &reference])?;
        Ok(listed
            .lines()
            .filter_map(|line| line.split_once('\t'))
            .find(|(_, name)| *name == reference)
            .map(|(sha, _)| CommitSha(sha.to_string())))
    }

    fn main_head(&self, worktree: &Worktree) -> Result<Option<CommitSha>, PortError> {
        let main = format!("refs/remotes/{REMOTE}/{}^{{commit}}", self.main);
        let output = self.run(&worktree.path, &["rev-parse", "-q", "--verify", &main])?;
        let head = output.stdout.trim();
        Ok((output.success && !head.is_empty()).then(|| CommitSha(head.to_string())))
    }

    fn build_history(
        &self,
        worktree: &Worktree,
        build: &CommitSha,
    ) -> Result<Vec<CommitSha>, PortError> {
        let path = &worktree.path;
        if self
            .git(path, &["rev-parse", "--is-shallow-repository"])?
            .trim()
            != "false"
        {
            return Err(failed("build history is shallow".to_string()));
        }
        let main = format!("refs/remotes/{REMOTE}/{}", self.main);
        let relation = self.run(path, &["merge-base", "--is-ancestor", &build.0, &main])?;
        if !relation.success {
            return Err(failed(format!(
                "build is not readable on main: {}",
                relation.stderr.trim()
            )));
        }
        let history = self.git(path, &["rev-list", &build.0])?;
        Ok(history
            .lines()
            .map(|line| CommitSha(line.to_string()))
            .collect())
    }

    fn merge_base(
        &self,
        worktree: &Worktree,
        commit: &CommitSha,
    ) -> Result<Option<CommitSha>, PortError> {
        let main = format!("refs/remotes/{REMOTE}/{}", self.main);
        let args = ["merge-base", commit.0.as_str(), main.as_str()];
        let output = self.run(&worktree.path, &args)?;
        // Exit 1 with nothing printed: no common commit. Main not fetched
        // fails too; either way the check had no base to diff against.
        let base = output.stdout.trim();
        Ok((output.success && !base.is_empty()).then(|| CommitSha(base.to_string())))
    }

    fn parents(
        &self,
        worktree: &Worktree,
        commit: &CommitSha,
    ) -> Result<Vec<CommitSha>, PortError> {
        let line = self.git(
            &worktree.path,
            &["rev-list", "--parents", "-n", "1", &commit.0],
        )?;
        Ok(line
            .split_whitespace()
            .skip(1)
            .map(|sha| CommitSha(sha.to_string()))
            .collect())
    }

    fn conflict_markers(
        &self,
        worktree: &Worktree,
        paths: &[String],
    ) -> Result<Vec<String>, PortError> {
        if paths.is_empty() {
            return Ok(Vec::new());
        }
        let mut found = self.grep_files(worktree, "HEAD", "^(<<<<<<<|>>>>>>>) ", paths)?;
        // A `=======` line alone is no proof: a file may hold one by its own
        // content, as a Markdown heading does. Count it three ways: the merge
        // may hold the separators each parent has, less those both took from
        // their merge base, so two headings each side added are kept and a
        // line the base already had is kept once. Any more is a leftover.
        // When each side rewrites a heading the base had, keeping both is
        // byte for byte the conflict with only `<<<<<<<` and `>>>>>>>` lines
        // removed: no rule can tell them apart, and this one parks both, as
        // every conflict parked before repairs.
        // The merge is the head, or the nearest merge down its first parents
        // when the job committed after it (t-802): its parents are the two
        // sides, not the repair merge a follow-up commit has as its only one.
        let nearest = self.git(
            &worktree.path,
            &[
                "rev-list",
                "--first-parent",
                "--min-parents=2",
                "-n",
                "1",
                "HEAD",
            ],
        )?;
        let merge = match nearest.is_empty() {
            true => self.head(&worktree.path)?,
            false => CommitSha(nearest),
        };
        let parents = self.parents(worktree, &merge)?;
        let base = match parents.as_slice() {
            [ours, theirs] => {
                let args = ["merge-base", ours.0.as_str(), theirs.0.as_str()];
                let output = self.run(&worktree.path, &args)?;
                output.success.then(|| output.stdout.trim().to_string())
            }
            _ => None,
        };
        for path in paths {
            if found.contains(path) {
                continue;
            }
            let merged = self.separators(worktree, "HEAD", path)?;
            let mut held = 0;
            for parent in &parents {
                held += self.separators(worktree, &parent.0, path)?;
            }
            if let Some(base) = &base {
                held = held.saturating_sub(self.separators(worktree, base, path)?);
            }
            if merged > held {
                found.push(path.clone());
            }
        }
        Ok(found)
    }

    fn is_main_merge(
        &self,
        worktree: &Worktree,
        commit: &CommitSha,
        onto: &CommitSha,
    ) -> Result<bool, PortError> {
        let path = &worktree.path;
        {
            // The fetch writes the shared `origin/main` ref: queue behind other lanes.
            let _clone = self.lock_clone_of(worktree)?;
            self.git(path, &["fetch", "--quiet", REMOTE, &self.main])?;
        }
        let main = format!("refs/remotes/{REMOTE}/{}", self.main);
        // A fast-forward: `git merge` makes no commit when `onto` is in main.
        if commit != onto
            && self.contains(path, &onto.0, &commit.0)?
            && self.contains(path, &commit.0, &main)?
        {
            return Ok(true);
        }
        let parents = self.git(path, &["rev-parse", &format!("{}^@", commit.0)])?;
        let parents: Vec<&str> = parents.lines().collect();
        let [first, second] = parents[..] else {
            return Ok(false);
        };
        Ok(first == onto.0
            && self.contains(path, second, &main)?
            && !self.contains(path, second, &onto.0)?)
    }

    fn reproduces_merge(&self, worktree: &Worktree, commit: &CommitSha) -> Result<bool, PortError> {
        let parents = self.parents(worktree, commit)?;
        let [first, second] = &parents[..] else {
            return Ok(false);
        };
        // A conflict or a failure to run is a merge git does not reproduce.
        let merged = match self.merge_tree(worktree, first, second) {
            Ok(merged) if merged.conflicted.is_empty() => merged,
            _ => return Ok(false),
        };
        let own = self.git(
            &worktree.path,
            &["rev-parse", &format!("{}^{{tree}}", commit.0)],
        )?;
        Ok(merged.tree == own)
    }

    fn merge_tree(
        &self,
        worktree: &Worktree,
        ours: &CommitSha,
        theirs: &CommitSha,
    ) -> Result<MergeTree, PortError> {
        // `-z --name-only --no-messages`: the tree, then each conflicted path
        // as stored, NUL-terminated. Exit 0 is clean, 1 a conflict; the tree
        // is written either way.
        let args = [
            "merge-tree",
            "--write-tree",
            "-z",
            "--name-only",
            "--no-messages",
            ours.0.as_str(),
            theirs.0.as_str(),
        ];
        let output = self.run(&worktree.path, &args)?;
        if !matches!(output.code, Some(0 | 1)) {
            return Err(output.failure(&args));
        }
        let mut fields = output.stdout.split('\0');
        let tree = fields.next().unwrap_or_default().trim().to_string();
        let mut conflicted: Vec<String> = Vec::new();
        for path in fields.take_while(|path| !path.is_empty()) {
            if !conflicted.iter().any(|known| known == path) {
                conflicted.push(path.to_string());
            }
        }
        Ok(MergeTree { tree, conflicted })
    }

    fn resolution(
        &self,
        worktree: &Worktree,
        commit: &CommitSha,
    ) -> Result<Option<Resolution>, PortError> {
        let path = &worktree.path;
        let parents = self.parents(worktree, commit)?;
        let [first, second] = &parents[..] else {
            return Ok(None);
        };
        let merged = self.merge_tree(worktree, first, second)?;
        let names = |from: &str, to: &str| -> Result<Vec<String>, PortError> {
            let args = ["diff", "--name-only", "-z", "--no-renames", from, to];
            let output = self.run(path, &args)?;
            if !output.success {
                return Err(output.failure(&args));
            }
            Ok(output
                .stdout
                .split('\0')
                .filter(|path| !path.is_empty())
                .map(str::to_string)
                .collect())
        };
        let differs = names(&merged.tree, &commit.0)?;
        let resolution = Resolution {
            conflicted: merged.conflicted,
            differs,
            ..Resolution::default()
        };
        let files = resolution.files();
        if files.is_empty() {
            return Ok(None);
        }
        // Pathspecs taken as written: a file name is never a glob.
        let literal = |files: &[String]| -> Vec<String> {
            files
                .iter()
                .map(|file| format!(":(literal){file}"))
                .collect()
        };
        let diff = |from: &str, files: &[String]| -> Result<String, PortError> {
            let mut args: Vec<String> = ["diff", "--no-color", "--no-ext-diff", "--no-renames"]
                .map(str::to_string)
                .to_vec();
            args.extend([from.to_string(), commit.0.clone(), "--".to_string()]);
            args.extend(literal(files));
            self.git(path, &args)
        };
        let shown = |diff: String| match diff.is_empty() {
            true => "(no difference)".to_string(),
            false => format!("```diff\n{diff}\n```"),
        };
        let mut text = String::new();
        if !resolution.differs.is_empty() {
            let against = shown(diff(&merged.tree, &resolution.differs)?);
            text.push_str(&format!(
                "### The merge commit {commit} against git's own merge of its parents\n\n{against}\n\n"
            ));
        }
        if !resolution.conflicted.is_empty() {
            for (side, parent) in [("this branch", first), ("the base branch", second)] {
                let against = shown(diff(&parent.0, &resolution.conflicted)?);
                text.push_str(&format!(
                    "### The conflicted files against {side} ({parent})\n\n{against}\n\n"
                ));
            }
        }
        let range = format!("{}..{}", first.0, second.0);
        let mut subjects = Vec::new();
        for file in &files {
            let spec = format!(":(literal){file}");
            let log = self.git(
                path,
                &["log", "--format=%s", range.as_str(), "--", spec.as_str()],
            )?;
            subjects.push((file.clone(), log.lines().map(str::to_string).collect()));
        }
        let remerged = self.remerged(worktree, commit)?;
        let mut binary = Vec::new();
        let mut undone = Vec::new();
        for file in &resolution.conflicted {
            match self.binary(worktree, first, second, file)? {
                true => binary.push(file.clone()),
                false => undone.extend(self.undone(worktree, commit, first, second, file)?),
            }
        }
        Ok(Some(Resolution {
            diff: text.trim_end().to_string(),
            subjects,
            remerged,
            binary,
            undone,
            ..resolution
        }))
    }

    fn follow_up(
        &self,
        worktree: &Worktree,
        merge: &CommitSha,
        head: &CommitSha,
    ) -> Result<FollowUp, PortError> {
        let path = &worktree.path;
        let (merge, head) = (merge.0.as_str(), head.0.as_str());
        // `-z`: a path is read as stored, never as git's quoted display.
        let args = ["diff", "--no-renames", "--numstat", "-z", merge, head];
        let numstat = self.run(path, &args)?;
        if !numstat.success {
            return Err(numstat.failure(&args));
        }
        // `added<TAB>removed<TAB>path<NUL>`; a binary file shows `-` for both.
        let files = numstat
            .stdout
            .split('\0')
            .filter_map(|entry| {
                let mut fields = entry.splitn(3, '\t');
                let (added, removed) = (fields.next()?, fields.next()?);
                Some(Remerged {
                    path: fields.next()?.to_string(),
                    conflicted: false,
                    added: added.parse().unwrap_or(0),
                    removed: removed.parse().unwrap_or(0),
                })
            })
            .collect();
        // No external diff and no color: a configured `diff.external` or
        // `color.diff` must not blank or decorate what the reviewer reads.
        // `--no-textconv --binary`: the text is the stored bytes, so a lossy
        // textconv driver cannot make two different changes read alike (t-1062).
        let diff = self.git(
            path,
            &[
                "diff",
                "--no-renames",
                "--no-ext-diff",
                "--no-textconv",
                "--binary",
                "--no-color",
                merge,
                head,
            ],
        )?;
        let range = format!("{merge}..{head}");
        let log = self.git(
            path,
            &["rev-list", "--first-parent", "--reverse", range.as_str()],
        )?;
        let commits = log.lines().map(|sha| CommitSha(sha.to_string())).collect();
        Ok(FollowUp {
            files,
            diff,
            commits,
        })
    }

    fn diff_stat(&self, worktree: &Worktree) -> Result<String, PortError> {
        let main = format!("refs/remotes/{REMOTE}/{}...HEAD", self.main);
        let stat = self.git(&worktree.path, &["diff", "--shortstat", main.as_str()])?;
        Ok(match stat.is_empty() {
            true => "no change".to_string(),
            false => stat,
        })
    }

    fn branch_lines(&self, worktree: &Worktree) -> Result<Vec<FileLines>, PortError> {
        let main = format!("refs/remotes/{REMOTE}/{}...HEAD", self.main);
        // `-M`: git's rename detection at its default threshold, whatever
        // `diff.renames` says. `-z`: paths as stored.
        let args = [
            "diff",
            "--numstat",
            "-z",
            "-M",
            "--no-ext-diff",
            main.as_str(),
        ];
        let output = self.run(&worktree.path, &args)?;
        if !output.success {
            return Err(output.failure(&args));
        }
        Ok(numstat_lines(&output.stdout))
    }

    fn moved_lines(&self, worktree: &Worktree) -> Result<Vec<MovedLines>, PortError> {
        let main = format!("refs/remotes/{REMOTE}/{}...HEAD", self.main);
        // Git marks moved lines only by colour, so each colour is set here,
        // whatever the user's config says: moved lines magenta and cyan,
        // others red and green. `-M` as `branch_lines` reads it; the
        // prefixes and `core.quotePath` fix how the `---`/`+++` names read.
        // A block moved with its indent changed (out of a nested module) is
        // still a move (t-1195).
        let args = [
            "-c",
            "core.quotePath=false",
            "-c",
            "color.diff.old=red",
            "-c",
            "color.diff.new=green",
            "-c",
            "color.diff.oldMoved=magenta",
            "-c",
            "color.diff.oldMovedAlternative=magenta",
            "-c",
            "color.diff.newMoved=cyan",
            "-c",
            "color.diff.newMovedAlternative=cyan",
            "diff",
            "--color=always",
            "--color-moved=zebra",
            "--color-moved-ws=allow-indentation-change",
            "-M",
            "--no-ext-diff",
            "--no-relative",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            main.as_str(),
        ];
        let output = self.run(&worktree.path, &args)?;
        if !output.success {
            return Err(output.failure(&args));
        }
        Ok(super::diff::moved_lines(&output.stdout))
    }

    fn lines_between(
        &self,
        worktree: &Worktree,
        from: &CommitSha,
        to: &CommitSha,
    ) -> Result<Vec<FileLines>, PortError> {
        let args = [
            "diff",
            "--numstat",
            "-z",
            "-M",
            "--no-ext-diff",
            from.0.as_str(),
            to.0.as_str(),
        ];
        let output = self.run(&worktree.path, &args)?;
        if !output.success {
            return Err(output.failure(&args));
        }
        Ok(numstat_lines(&output.stdout))
    }

    fn worktree_diff(&self, worktree: &Worktree) -> Result<String, PortError> {
        // Intent-to-add puts each untracked file in an index with no
        // content, so the diff shows it as a new file; ignored files stay
        // out. The index is a copy: the worktree's own is not touched.
        let index = self.git(&worktree.path, &["rev-parse", "--git-path", "index"])?;
        let index = worktree.path.join(index);
        let mut copy = index.clone().into_os_string();
        // One copy per call: two calls on a worktree must not share an
        // index, or one removes it under the other.
        static CALLS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let call = CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        copy.push(format!(".yard-diff-{}-{call}", std::process::id()));
        let copy = PathBuf::from(copy);
        // No index yet: git starts the copy empty.
        let _ = fs::copy(&index, &copy);
        // The copy is dated far in the past, so git takes every entry as
        // racy and compares the file's content, not only its stat data: a
        // rewrite of the same size in the same timestamp tick as the
        // entry's add would otherwise look clean (t-841).
        if let Ok(file) = fs::File::options().write(true).open(&copy) {
            let past = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1);
            let _ = file.set_modified(past);
        }
        let env = [("GIT_INDEX_FILE", copy.as_os_str())];
        let result = (|| {
            self.git_env(&worktree.path, &["add", "--intent-to-add", "--", "."], &env)?;
            let args = ["diff", "--no-color", "--no-ext-diff", "HEAD"];
            let output = self.run_env(&worktree.path, &args, &env)?;
            if !output.success {
                return Err(output.failure(&args));
            }
            Ok(output.stdout)
        })();
        let _ = fs::remove_file(&copy);
        result
    }

    fn uncommitted(&self, worktree: &Worktree) -> Result<String, PortError> {
        let main = format!("refs/remotes/{REMOTE}/{}", self.main);
        // The branch's work whether or not it was committed: the diff runs
        // from where the branch left main to the files as they stand.
        let base = self
            .git(&worktree.path, &["merge-base", main.as_str(), "HEAD"])
            .unwrap_or_else(|_| "HEAD".to_string());
        let status = self.git(&worktree.path, &["status", "--short"])?;
        let diff = self.git(&worktree.path, &["diff", base.as_str()])?;
        let mut text = format!("{status}\n\n{diff}");
        let args = ["ls-files", "--others", "--exclude-standard", "-z"];
        let output = self.run(&worktree.path, &args)?;
        if !output.success {
            return Err(output.failure(&args));
        }
        for path in output.stdout.split('\0').filter(|path| !path.is_empty()) {
            // A file that is not text, or cannot be read, is named by the
            // status above and not shown.
            if let Ok(content) = fs::read_to_string(worktree.path.join(path)) {
                text.push_str(&format!("\n\nnew file {path}:\n{content}"));
            }
        }
        if text.len() > UNCOMMITTED_MAX {
            let mut end = UNCOMMITTED_MAX;
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            text.truncate(end);
            text.push_str("\n\n[cut: run `git diff` for the rest]");
        }
        Ok(text.trim().to_string())
    }

    fn changed_paths(&self, worktree: &Worktree) -> Result<Vec<String>, PortError> {
        // The branch may have been rerooted into a clone whose tracking ref
        // predates its head. Fetch under the clone lock before reading it.
        let _clone = self.lock_clone_of(worktree)?;
        self.git(&worktree.path, &["fetch", "--quiet", REMOTE, &self.main])?;
        let main = format!("refs/remotes/{REMOTE}/{}...HEAD", self.main);
        // `-z`: each path is written as stored, with no quoting for non-ASCII,
        // tabs or newlines, and NUL-terminated. `--no-renames`: a rename shows
        // as the source's deletion and the destination's addition, so a move
        // out of a deep path is seen. Not trimmed: a path may begin or end in
        // whitespace.
        let args = ["diff", "--name-only", "-z", "--no-renames", main.as_str()];
        let output = self.run(&worktree.path, &args)?;
        if !output.success {
            return Err(output.failure(&args));
        }
        Ok(output
            .stdout
            .split('\0')
            .filter(|path| !path.is_empty())
            .map(str::to_string)
            .collect())
    }

    fn already_on_main(&self, worktree: &Worktree) -> Result<Option<OnMain>, PortError> {
        let path = &worktree.path;
        {
            // Current main, not the last fetch: a main that reverted the
            // change since must not close the ticket. The fetch writes the
            // shared remote-tracking ref: queue behind other lanes.
            let _clone = self.lock_clone_of(worktree)?;
            self.git(path, &["fetch", "--quiet", REMOTE, &self.main])?;
        }
        let main = format!("refs/remotes/{REMOTE}/{}", self.main);
        // What a merge of main into the branch would make: when that tree is
        // main's own, the merge changes nothing, whether or not main was
        // merged in already and whatever main did since the merge base.
        let args = [
            "merge-tree",
            "--write-tree",
            "--no-messages",
            main.as_str(),
            "HEAD",
        ];
        let merged = self.run(path, &args)?;
        if merged.code != Some(0) {
            // Exit 1 is a conflict: the branch differs from main.
            return if merged.code == Some(1) {
                Ok(None)
            } else {
                Err(merged.failure(&args))
            };
        }
        let merged = merged
            .stdout
            .lines()
            .next()
            .unwrap_or("")
            .trim()
            .to_string();
        let tip = format!("{main}^{{tree}}");
        if merged != self.git(path, &["rev-parse", "--verify", tip.as_str()])? {
            return Ok(None);
        }
        // The paths the branch's own commits change: those main lacks, a
        // merge of main left out. None when main already holds them all
        // (landed whole by a merge or a fast-forward): no commit is named.
        let own = format!("{main}..HEAD");
        let args = [
            "log",
            "--no-merges",
            "--no-renames",
            "--format=",
            "--name-only",
            "-z",
            own.as_str(),
        ];
        let output = self.run(path, &args)?;
        if !output.success {
            return Err(output.failure(&args));
        }
        let mut paths: Vec<String> = Vec::new();
        for name in output.stdout.split('\0') {
            let name = name.trim_start_matches('\n');
            if !name.is_empty() && !paths.iter().any(|seen| seen == name) {
                paths.push(name.to_string());
            }
        }
        if paths.is_empty() {
            return Ok(Some(OnMain { commit: None }));
        }
        // Main's commits since the branch left it that touch those paths,
        // oldest first: the carrier is the first whose files are the
        // branch's, as a later edit of the same file is not the change.
        let base = self.git(path, &["merge-base", main.as_str(), "HEAD"])?;
        let range = format!("{base}..{main}");
        let mut args = vec![
            "--literal-pathspecs".to_string(),
            "log".to_string(),
            "--reverse".to_string(),
            "--format=%H".to_string(),
            range,
            "--".to_string(),
        ];
        args.extend(paths.iter().cloned());
        let candidates = self.git(path, &args)?;
        let blob = |rev: &str, file: &str| -> Result<Option<String>, PortError> {
            let spec = format!("{rev}:{file}");
            let out = self.run(path, &["rev-parse", "--verify", "--quiet", spec.as_str()])?;
            Ok(out.success.then(|| out.stdout.trim().to_string()))
        };
        for candidate in candidates.lines() {
            let mut same = true;
            for file in &paths {
                if blob(candidate, file)? != blob("HEAD", file)? {
                    same = false;
                    break;
                }
            }
            if same {
                return Ok(Some(OnMain {
                    commit: Some(CommitSha(candidate.to_string())),
                }));
            }
        }
        Ok(Some(OnMain { commit: None }))
    }

    fn pushed_paths(&self, worktree: &Worktree, source: &str) -> Result<Vec<String>, PortError> {
        if source.starts_with('-') {
            return Err(PortError::Failed {
                port: "git",
                message: format!("`{source}` is not a commit"),
            });
        }
        let commit = format!("{source}^{{commit}}");
        let verify = ["rev-parse", "--verify", "--end-of-options", commit.as_str()];
        // Another ticket's pushed commit (say the merge of main its own
        // wait_ci made) may never have reached this clone: a full sha the
        // clone lacks is fetched by its own name before it is read (t-987).
        let is_sha = source.len() == 40 && source.bytes().all(|byte| byte.is_ascii_hexdigit());
        if is_sha && self.run(&worktree.path, &verify)?.code != Some(0) {
            let _clone = self.lock_clone_of(worktree)?;
            self.git(&worktree.path, &["fetch", "--quiet", REMOTE, source])?;
        }
        let head = self.git(&worktree.path, &verify)?;
        let range = format!("refs/remotes/{REMOTE}/{}..{head}", self.main);
        // A merge is shown by its remerge diff: against what git's own merge
        // of its parents would have made, so an evil merge's edits and a
        // conflict's resolution are seen, but not what a merge of main
        // brought in (t-1103). `-m` showed a merge against each parent, and
        // against the branch side that is all of main's changes. Each commit
        // on its own: an edit a later commit reverts is in the push, though
        // not in the net diff.
        let args = [
            "log",
            "--diff-merges=remerge",
            "--no-renames",
            "--name-only",
            "--format=",
            "-z",
            range.as_str(),
        ];
        // Remerge shows only two-parent merges, so an octopus merge's own
        // edits are read from its combined diff: the files that differ from
        // every parent, which main's changes never do.
        let octopus = [
            "log",
            "--merges",
            "--diff-merges=combined",
            "--no-renames",
            "--name-only",
            "--format=",
            "-z",
            range.as_str(),
        ];
        let mut paths: Vec<String> = Vec::new();
        for args in [&args[..], &octopus[..]] {
            let output = self.run(&worktree.path, args)?;
            if !output.success {
                return Err(output.failure(args));
            }
            for path in output.stdout.split('\0').filter(|path| !path.is_empty()) {
                if !paths.iter().any(|seen| seen == path) {
                    paths.push(path.to_string());
                }
            }
        }
        Ok(paths)
    }

    fn workflows(&self, worktree: &Worktree) -> Result<Vec<String>, PortError> {
        let args = ["ls-tree", "-z", "--name-only", "HEAD", ".github/workflows/"];
        let output = self.run(&worktree.path, &args)?;
        if !output.success {
            return Err(output.failure(&args));
        }
        let mut texts = Vec::new();
        for path in output.stdout.split('\0').filter(|path| !path.is_empty()) {
            let object = format!("HEAD:{path}");
            let args = ["show", object.as_str()];
            let output = self.run(&worktree.path, &args)?;
            if !output.success {
                return Err(output.failure(&args));
            }
            texts.push(output.stdout);
        }
        Ok(texts)
    }

    fn workflow_files(&self, worktree: &Worktree) -> Result<WorkflowFiles, PortError> {
        let head = self.head(&worktree.path)?;
        self.workflow_files_at(worktree, &head, None)
    }

    fn on_main(&self, worktree: &Worktree, paths: &[String]) -> Result<Vec<String>, PortError> {
        let mut found = Vec::new();
        let main = format!("refs/remotes/{REMOTE}/{}", self.main);
        for path in paths {
            // `ls-tree` succeeds with no output for a path the tree lacks and
            // fails for a ref or object it cannot read, which `cat-file -e`
            // does not tell apart: an unreadable base is an error, not a
            // missing file.
            let listed = self.git(
                &worktree.path,
                &["ls-tree", "--name-only", main.as_str(), "--", path.as_str()],
            )?;
            if !listed.is_empty() {
                found.push(path.clone());
            }
        }
        Ok(found)
    }

    fn base_dir(&self, repo: &str, dir: &str) -> Result<Vec<DirFile>, PortError> {
        let relative = repo_path(repo)?;
        let clone = Worktree {
            path: self.clones.join(&relative),
            branch: String::new(),
        };
        {
            // The fetch writes the shared `origin/<main>` ref: queue behind lanes.
            let _clone = self.lock_clone(&relative)?;
            self.git(&clone.path, &["fetch", "--quiet", REMOTE])?;
        }
        let main = format!("refs/remotes/{REMOTE}/{}", self.main);
        self.files_in(&clone, &main, dir)
    }

    fn commit_on_base(&self, repo: &str, commit: &str) -> Result<bool, PortError> {
        if commit.is_empty() || !commit.chars().all(|c| c.is_ascii_hexdigit()) {
            return Ok(false);
        }
        let relative = repo_path(repo)?;
        let clone = self.clones.join(&relative);
        {
            // The fetch writes the shared `origin/<main>` ref: queue behind lanes.
            let _clone = self.lock_clone(&relative)?;
            self.git(&clone, &["fetch", "--quiet", REMOTE])?;
        }
        let main = format!("refs/remotes/{REMOTE}/{}", self.main);
        let object = format!("{commit}^{{commit}}");
        if self
            .git(&clone, &["cat-file", "-e", object.as_str()])
            .is_err()
        {
            return Ok(false);
        }
        Ok(self
            .git(
                &clone,
                &["merge-base", "--is-ancestor", commit, main.as_str()],
            )
            .is_ok())
    }

    fn paths_between(
        &self,
        repo: &str,
        from: &str,
        to: &str,
        paths: &[&str],
    ) -> Result<Vec<String>, PortError> {
        for commit in [from, to] {
            if commit.is_empty() || !commit.chars().all(|c| c.is_ascii_hexdigit()) {
                return Err(PortError::Failed {
                    port: "git",
                    message: format!("{commit:?} is not a commit hash"),
                });
            }
        }
        let relative = repo_path(repo)?;
        let clone = self.clones.join(&relative);
        {
            // The fetch writes the shared `origin/<main>` ref: queue behind lanes.
            let _clone = self.lock_clone(&relative)?;
            self.git(&clone, &["fetch", "--quiet", REMOTE])?;
        }
        let mut args = vec!["diff", "--name-only", "--no-renames", from, to, "--"];
        args.extend(paths);
        let names = self.git(&clone, &args)?;
        Ok(names.lines().map(str::to_string).collect())
    }

    fn has_line(
        &self,
        worktree: &Worktree,
        commit: &CommitSha,
        path: &str,
        line: &str,
    ) -> Result<bool, PortError> {
        let Some(text) = self.file_at(worktree, &commit.0, path)? else {
            return Ok(false);
        };
        let line = line.trim();
        Ok(!line.is_empty() && text.lines().any(|held| held.trim() == line))
    }

    fn main_holds(
        &self,
        worktree: &Worktree,
        path: &str,
        quotes: &[String],
    ) -> Result<bool, PortError> {
        {
            // The fetch writes the shared `origin/<main>` ref: queue behind
            // other lanes. Main as it is now, not as the lane last fetched
            // it: a review can run long after that. Nothing is merged.
            let _clone = self.lock_clone_of(worktree)?;
            self.git(&worktree.path, &["fetch", "--quiet", REMOTE, &self.main])?;
        }
        let main = format!("refs/remotes/{REMOTE}/{}", self.main);
        let Some(text) = self.file_at(worktree, &main, path)? else {
            return Ok(false);
        };
        Ok(quotes.iter().all(|quote| text.contains(quote.trim())))
    }

    fn base_holds(
        &self,
        worktree: &Worktree,
        commit: &CommitSha,
        path: &str,
        lines: &[u32],
        quotes: &[String],
    ) -> Result<bool, PortError> {
        self.holds_at_base(worktree, commit, path, lines, quotes)
    }

    fn main_dir(&self, worktree: &Worktree, dir: &str) -> Result<Vec<DirFile>, PortError> {
        {
            // The fetch writes the shared `origin/<main>` ref: queue behind
            // other lanes. Nothing is merged.
            let _clone = self.lock_clone_of(worktree)?;
            self.git(&worktree.path, &["fetch", "--quiet", REMOTE, &self.main])?;
        }
        let main = format!("refs/remotes/{REMOTE}/{}", self.main);
        self.files_in(worktree, &main, dir)
    }

    fn dir_at(
        &self,
        worktree: &Worktree,
        commit: &CommitSha,
        dir: &str,
    ) -> Result<Vec<DirFile>, PortError> {
        self.files_in(worktree, &commit.0, dir)
    }

    fn exists_on_base(&self, repo: &str, path: &str) -> Result<bool, PortError> {
        let relative = repo_path(repo)?;
        let clone = self.clones.join(&relative);
        {
            // The fetch writes the shared `origin/<main>` ref: queue behind lanes.
            let _clone = self.lock_clone(&relative)?;
            self.git(&clone, &["fetch", "--quiet", REMOTE])?;
        }
        let main = format!("refs/remotes/{REMOTE}/{}", self.main);
        let path = git_path(path);
        if path.is_empty() {
            return Ok(false);
        }
        // `-z` leaves names unquoted. A directory, or a path that names
        // what is inside one, is no file; nor is a symlink (mode 120000),
        // which holds no text itself and may dangle.
        let listed = self.git(
            &clone,
            &["ls-tree", "-z", main.as_str(), "--", path.as_str()],
        )?;
        Ok(listed.split('\0').any(|entry| {
            entry.split_once('\t').is_some_and(|(meta, name)| {
                let mut meta = meta.split(' ');
                name == path
                    && matches!(meta.next(), Some("100644" | "100755"))
                    && meta.next() == Some("blob")
            })
        }))
    }

    fn ahead_of_main(&self, worktree: &Worktree) -> Result<bool, PortError> {
        let main = format!("refs/remotes/{REMOTE}/{}", self.main);
        Ok(!self.contains(&worktree.path, "HEAD", &main)?)
    }

    fn is_ancestor(
        &self,
        worktree: &Worktree,
        ancestor: &CommitSha,
        descendant: &CommitSha,
    ) -> Result<bool, PortError> {
        let path = &worktree.path;
        {
            // The fetch writes the shared `origin/<branch>` ref: queue behind other lanes.
            let _clone = self.lock_clone_of(worktree)?;
            // Commits the clone already holds are used as they are: the
            // branch may have been rewritten or deleted since it was read
            // (t-914). The branch is fetched only when one of the two is
            // missing, and a commit it does not bring is fetched by its own
            // name; a failed branch fetch is an error only if that fails.
            let held = |sha: &CommitSha| -> Result<bool, PortError> {
                let probe = format!("{}^{{commit}}", sha.0);
                Ok(self.run(path, &["cat-file", "-e", &probe])?.code == Some(0))
            };
            if !(held(ancestor)? && held(descendant)?) {
                let target = self.upstream(path, &worktree.branch)?;
                let _ = self.git(path, &["fetch", "--quiet", REMOTE, &target]);
                for sha in [descendant, ancestor] {
                    if !held(sha)? {
                        self.git(path, &["fetch", "--quiet", REMOTE, &sha.0])?;
                    }
                }
            }
        }
        self.contains(path, &ancestor.0, &descendant.0)
    }

    fn remove_worktree(&self, repo: &str, ticket: TicketId) -> Result<Worktree, PortError> {
        let relative = repo_path(repo)?;
        let clone = self.clones.join(&relative);
        let worktree = self.located(&relative, ticket);
        let path = &worktree.path;
        let _clone = self.lock_clone(&relative)?;
        if path.exists() {
            // Twice `--force`: also a locked worktree, and untracked and
            // ignored files such as build output.
            let args = [
                "worktree".as_ref(),
                "remove".as_ref(),
                "--force".as_ref(),
                "--force".as_ref(),
                path.as_os_str(),
            ];
            let removed = self.run(&clone, &args)?;
            // Only a leftover git no longer knows as a worktree, inside the
            // worktree root, is deleted by hand; any other failure is an error.
            if !removed.success && path.exists() {
                if self.registered(&clone, path)? || !self.inside_root(path)? {
                    return Err(removed.failure(&args));
                }
                fs::remove_dir_all(path).map_err(|error| {
                    failed(format!("cannot remove {}: {error}", path.display()))
                })?;
            }
        }
        self.git(&clone, &["worktree", "prune"])?;
        forget_sessions(path, &|name| std::env::var(name).ok())?;
        // The ticket's scratch checkout goes with its worktree.
        self.drop_scratch(&clone, &relative, ticket)?;
        Ok(worktree)
    }

    fn remove_scratch_checkout(&self, repo: &str, ticket: TicketId) -> Result<(), PortError> {
        let relative = repo_path(repo)?;
        let clone = self.clones.join(&relative);
        let _clone = self.lock_clone(&relative)?;
        self.drop_scratch(&clone, &relative, ticket)
    }

    fn clear_build(
        &self,
        repo: &str,
        ticket: TicketId,
        paths: Option<&[String]>,
    ) -> Result<Vec<super::super::ClearedPath>, PortError> {
        let path = self.located(&repo_path(repo)?, ticket).path;
        if !path.is_dir() {
            return Ok(Vec::new());
        }
        self.clear_paths(&path, paths)
    }

    fn delete_branch(
        &self,
        repo: &str,
        ticket: TicketId,
        imported: Option<&str>,
    ) -> Result<String, PortError> {
        let relative = repo_path(repo)?;
        let clone = self.clones.join(&relative);
        let local = self.located(&relative, ticket).branch;
        let branch = match imported {
            Some(branch) => branch.to_string(),
            None => self.upstream(&clone, &local)?,
        };
        let reference = format!("refs/heads/{branch}");
        self.delete_remote_ref(&clone, &relative, ticket, "branch", &reference)?;
        // The work saved after each job belongs to the ticket's own branch,
        // even when the remote branch was imported.
        let saved = wip_ref(&local);
        self.delete_remote_ref(&clone, &relative, ticket, "wip", &saved)?;
        Ok(branch)
    }

    fn state(&self, repo: &str, ticket: TicketId) -> Result<Option<WorktreeState>, PortError> {
        let path = self.located(&repo_path(repo)?, ticket).path;
        if !path.exists() {
            return Ok(None);
        }
        Ok(Some(WorktreeState {
            head: self.head(&path)?,
            uncommitted: self.uncommitted(&path)?,
        }))
    }

    fn save_closed(&self, repo: &str, ticket: TicketId) -> Result<Option<CommitSha>, PortError> {
        let worktree = self.located(&repo_path(repo)?, ticket);
        if !worktree.path.exists() {
            return Ok(None);
        }
        let snapshot = self.closed_commit(&worktree, ticket)?;
        let Some(commit) = self.prepare_closed(&worktree, ticket, &snapshot)? else {
            return Ok(None);
        };
        let _clone = self.lock_clone_of(&worktree)?;
        // The ref is yard's own: a second close replaces what a first one
        // that failed later left there.
        let refspec = format!("+{}:{}", commit.0, closed_ref(ticket));
        self.git(&worktree.path, &["push", "--quiet", REMOTE, &refspec])?;
        Ok(Some(commit))
    }

    fn closed_workflows(
        &self,
        repo: &str,
        ticket: TicketId,
    ) -> Result<Option<super::super::ClosedWorkflows>, PortError> {
        let worktree = self.located(&repo_path(repo)?, ticket);
        if !worktree.path.exists() {
            return Ok(None);
        }
        let snapshot = self.closed_commit(&worktree, ticket)?;
        let Some(commit) = self.prepare_closed(&worktree, ticket, &snapshot)? else {
            return Ok(None);
        };
        let reference = closed_ref(ticket);
        let files = self
            .workflow_files_at(&worktree, &snapshot, Some(&reference))?
            .files;
        Ok(Some(super::super::ClosedWorkflows { commit, files }))
    }

    fn bundle_commit(
        &self,
        repo: &str,
        ticket: TicketId,
        commit: &CommitSha,
    ) -> Result<Vec<u8>, PortError> {
        self.bundle_of(repo, ticket, commit)
    }

    fn delete_closed(&self, repo: &str, ticket: TicketId) -> Result<(), PortError> {
        let relative = repo_path(repo)?;
        let clone = self.clones.join(&relative);
        let _clone = self.lock_clone(&relative)?;
        self.delete_remote_ref(&clone, &relative, ticket, "closed", &closed_ref(ticket))
    }

    fn check_saved(
        &self,
        repo: &str,
        ticket: TicketId,
        saved: &CommitSha,
        branch: &str,
    ) -> Result<(), PortError> {
        let relative = repo_path(repo)?;
        let own = self.located(&relative, ticket).branch;
        if !self.keeps(repo, &own, saved)? {
            return Ok(());
        }
        let reference = format!("refs/heads/{branch}");
        let remote = self.git(
            &self.clones.join(&relative),
            &["ls-remote", "--heads", REMOTE, &reference],
        )?;
        if remote.split_whitespace().next() == Some(saved.0.as_str()) {
            return Ok(());
        }
        // Read the clone, not a lane worktree (which may have been removed).
        let worktree = Worktree {
            path: self.clones.join(&relative),
            branch: own,
        };
        let files =
            self.workflow_files_at(&worktree, saved, Some(&format!("refs/heads/{branch}")))?;
        super::super::saved_workflow_refusal(ticket, saved, branch, &files.files)
    }

    fn push_saved(
        &self,
        repo: &str,
        ticket: TicketId,
        saved: &CommitSha,
        branch: &str,
    ) -> Result<bool, PortError> {
        self.check_saved(repo, ticket, saved, branch)?;
        let relative = repo_path(repo)?;
        let clone = self.clones.join(&relative);
        let _clone = self.lock_clone(&relative)?;
        let own = self.located(&relative, ticket).branch;
        let kept = self.keeps(repo, &own, saved)?;
        let wip = wip_ref(&own);
        let reference = format!("refs/heads/{branch}");
        if !self
            .git(&clone, &["ls-remote", "--heads", REMOTE, &reference])?
            .is_empty()
        {
            let tracking = format!("refs/remotes/{REMOTE}/{branch}");
            self.git(
                &clone,
                &[
                    "fetch",
                    "--quiet",
                    REMOTE,
                    &format!("+{reference}:{tracking}"),
                ],
            )?;
            let tip = self.git(&clone, &["rev-parse", &format!("{tracking}^{{commit}}")])?;
            // Only a remotely saved wip needs fetching. A kept save is
            // already in this clone and its wip ref may be absent or stale.
            if tip == saved.0 {
                return Ok(false);
            }
            if !kept {
                self.git(
                    &clone,
                    &["fetch", "--quiet", REMOTE, &format!("+{wip}:{wip}")],
                )?;
            }
            let saved_commit =
                self.git(&clone, &["rev-parse", &format!("{}^{{commit}}", saved.0)])?;
            if tip == saved_commit {
                return Ok(false);
            }
            // A merge of the saved head that an earlier pass pushed (t-918)
            // and whose record then failed: the branch holds it, with the
            // saved head's tree. Nothing to push.
            let parents = self.git(&clone, &["rev-list", "--parents", "-n1", &tip])?;
            let parents: Vec<&str> = parents.split_whitespace().skip(1).collect();
            if parents.len() == 2
                && parents[1] == saved_commit
                && self.git(&clone, &["rev-parse", &format!("{tip}^{{tree}}")])?
                    == self.git(&clone, &["rev-parse", &format!("{saved_commit}^{{tree}}")])?
            {
                return Ok(false);
            }
            // A branch past the saved head is not one that holds it as its
            // head: say so, and write nothing.
            if self.contains(&clone, &saved.0, &tracking)? {
                return Err(PortError::Failed {
                    port: "git",
                    message: format!(
                        "branch {branch} has moved past the saved head {}: it is not moved back",
                        saved.0
                    ),
                });
            }
            // A saved head beside the branch's head (the same first parent:
            // a job amended a pushed commit) is pushed as a merge of the
            // two, as `push_commit` pushes one (t-894, t-918), leased on the
            // head it was built on.
            if !self.contains(&clone, &tip, &saved_commit)?
                && let Some(merged) =
                    self.merge_sibling(&clone, &CommitSha(saved_commit.clone()), &tip)?
            {
                let lease = format!("--force-with-lease={reference}:{tip}");
                let refspec = format!("{}:{reference}", merged.0);
                self.git(&clone, &["push", "--quiet", &lease, REMOTE, &refspec])?;
                return Ok(true);
            }
        } else if !kept {
            self.git(
                &clone,
                &["fetch", "--quiet", REMOTE, &format!("+{wip}:{wip}")],
            )?;
        }
        // No `+`: a branch that moved on another path refuses the push.
        let source = if kept {
            kept_ref(&own)
        } else {
            saved.0.clone()
        };
        let refspec = format!("{source}:{reference}");
        self.git(&clone, &["push", "--quiet", REMOTE, &refspec])?;
        Ok(true)
    }
}

/// `git diff --numstat -z -M`'s records: `added<TAB>deleted<TAB>path<NUL>`,
/// or for a rename `added<TAB>deleted<TAB><NUL>from<NUL>to<NUL>`, read under
/// the path it has now. A binary file shows `-` for both counts: none.
pub(crate) fn numstat_lines(stdout: &str) -> Vec<FileLines> {
    let mut fields = stdout.split('\0');
    let mut files = Vec::new();
    while let Some(record) = fields.next() {
        let mut counts = record.splitn(3, '\t');
        let (Some(added), Some(deleted), Some(path)) =
            (counts.next(), counts.next(), counts.next())
        else {
            continue;
        };
        let path = match path.is_empty() {
            true => {
                let _from = fields.next();
                match fields.next() {
                    Some(to) => to.to_string(),
                    None => continue,
                }
            }
            false => path.to_string(),
        };
        files.push(FileLines {
            path,
            added: added.parse().unwrap_or(0),
            deleted: deleted.parse().unwrap_or(0),
        });
    }
    files
}
