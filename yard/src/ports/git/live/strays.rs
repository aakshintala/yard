//! What a review or verify job left in the worktree, put back
//! (`docs/design/pipeline.md`, the review and verify nodes): a reviewer
//! produces findings, not work, so a file it changed or wrote is discarded.

use super::LiveGit;
use crate::ports::PortError;
use crate::ports::git::Worktree;
use crate::types::CommitSha;

impl LiveGit {
    /// [`crate::ports::git::Git::stray_paths`]: the paths `git status
    /// --porcelain` names, each untracked file on its own.
    pub(super) fn stray_paths_in(&self, worktree: &Worktree) -> Result<Vec<String>, PortError> {
        // `-z`: each path as stored, NUL-terminated, never quoted. With
        // `--no-renames` each entry is one `XY path`.
        let args = [
            "status",
            "--porcelain=v1",
            "-z",
            "--no-renames",
            "--untracked-files=all",
        ];
        let output = self.run(&worktree.path, &args)?;
        if !output.success {
            return Err(output.failure(&args));
        }
        Ok(output
            .stdout
            .split('\0')
            .filter_map(|entry| entry.get(3..))
            .filter(|path| !path.is_empty())
            .map(str::to_string)
            .collect())
    }

    /// [`crate::ports::git::Git::differ_from`]: each stray whose file, read
    /// as `git hash-object` reads it, is not the blob `commit` holds at its
    /// path. One on a single side, or not a file in the worktree (a link, a
    /// directory), differs.
    pub(super) fn differ_from_in(
        &self,
        worktree: &Worktree,
        commit: &CommitSha,
    ) -> Result<Vec<String>, PortError> {
        let dir = &worktree.path;
        let readable = format!("{}^{{commit}}", commit.0);
        self.git(
            dir,
            &["rev-parse", "--verify", "--quiet", readable.as_str()],
        )?;
        let mut differ = Vec::new();
        for path in self.stray_paths_in(worktree)? {
            let spec = format!("{}:{path}", commit.0);
            let there = self.run(dir, &["rev-parse", "--verify", "--quiet", spec.as_str()])?;
            let there = there.success.then(|| there.stdout.trim().to_string());
            let meta = std::fs::symlink_metadata(dir.join(&path)).ok();
            let same = match meta {
                // Gone here: the same as main's copy only when main has none.
                None => there.is_none(),
                Some(meta) if meta.is_file() => {
                    let here = self.git(dir, &["hash-object", "--", path.as_str()])?;
                    there.as_deref() == Some(here.as_str())
                }
                // A link or a directory is never a regular file's copy.
                Some(_) => false,
            };
            if !same {
                differ.push(path);
            }
        }
        Ok(differ)
    }

    /// [`crate::ports::git::Git::discard_strays`]: the strays, and when there
    /// are any, `reset --hard to` and `clean -ff -d`, which leaves ignored
    /// files.
    pub(super) fn discard_strays_in(
        &self,
        worktree: &Worktree,
        to: &CommitSha,
    ) -> Result<Vec<String>, PortError> {
        let path = &worktree.path;
        let strays = self.stray_paths_in(worktree)?;
        if strays.is_empty() {
            return Ok(strays);
        }
        self.git(path, &["reset", "--quiet", "--hard", to.0.as_str()])?;
        // `-f` twice: git refuses to delete an untracked nested repository
        // with one.
        self.git(path, &["clean", "--quiet", "-f", "-f", "-d"])?;
        Ok(strays)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use super::LiveGit;
    use crate::ports::git::{Git, Worktree};
    use crate::types::CommitSha;

    fn git(live: &LiveGit, dir: &Path, args: &[&str]) -> String {
        live.git(dir, args).unwrap()
    }

    /// A tracked file edited and an untracked one written are named and
    /// discarded, the worktree back at the head given; an ignored file stays.
    #[test]
    fn strays_are_named_and_discarded_and_ignored_files_stay() {
        let root = crate::testing::temp_path("live-git-strays");
        let _ = fs::remove_dir_all(&root);
        let dir = root.join("t-1");
        fs::create_dir_all(&dir).unwrap();
        let live = LiveGit::new(root.join("clones"), root.join("worktrees"));
        git(&live, &dir, &["init", "--quiet", "-b", "yard/t-1"]);
        git(&live, &dir, &["config", "user.name", "yard test"]);
        git(
            &live,
            &dir,
            &["config", "user.email", "yard-test@example.invalid"],
        );
        git(&live, &dir, &["config", "commit.gpgsign", "false"]);
        fs::write(dir.join("lib.rs"), "fn widget() {}\n").unwrap();
        fs::write(dir.join(".gitignore"), "target/\n").unwrap();
        git(&live, &dir, &["add", "lib.rs", ".gitignore"]);
        git(&live, &dir, &["commit", "--quiet", "-m", "first"]);
        let head = CommitSha(git(&live, &dir, &["rev-parse", "HEAD"]));
        let worktree = Worktree {
            path: dir.clone(),
            branch: "yard/t-1".to_string(),
        };

        assert!(live.discard_strays(&worktree, &head).unwrap().is_empty());

        fs::write(dir.join("lib.rs"), "fn widget() { todo!() }\n").unwrap();
        fs::create_dir_all(dir.join("notes")).unwrap();
        fs::write(dir.join("notes/review.md"), "stray\n").unwrap();
        fs::create_dir_all(dir.join("target")).unwrap();
        fs::write(dir.join("target/cache"), "build output\n").unwrap();

        let mut strays = live.discard_strays(&worktree, &head).unwrap();
        strays.sort();

        assert_eq!(strays, ["lib.rs", "notes/review.md"]);
        assert!(!live.changed(&worktree).unwrap());
        assert!(!dir.join("notes").exists());
        assert_eq!(
            fs::read_to_string(dir.join("lib.rs")).unwrap(),
            "fn widget() {}\n"
        );
        assert!(dir.join("target/cache").exists());
        assert_eq!(live.current_head(&worktree).unwrap(), head);
        let _ = fs::remove_dir_all(&root);
    }

    /// Only the changes whose file is not the commit's copy are named: an
    /// edit, a new file and a deleted one, not a file written back to the
    /// commit's text nor one deleted that the commit does not have either.
    #[test]
    fn differ_from_names_the_changes_that_are_not_the_commits_copy() {
        let root = crate::testing::temp_path("live-git-differ-from");
        let _ = fs::remove_dir_all(&root);
        let dir = root.join("t-1");
        fs::create_dir_all(dir.join("screens")).unwrap();
        let live = LiveGit::new(root.join("clones"), root.join("worktrees"));
        git(&live, &dir, &["init", "--quiet", "-b", "yard/t-1"]);
        git(&live, &dir, &["config", "user.name", "yard test"]);
        git(
            &live,
            &dir,
            &["config", "user.email", "yard-test@example.invalid"],
        );
        git(&live, &dir, &["config", "commit.gpgsign", "false"]);
        for name in ["home", "thread", "about"] {
            fs::write(dir.join(format!("screens/{name}.txt")), "main\n").unwrap();
        }
        git(&live, &dir, &["add", "screens"]);
        git(&live, &dir, &["commit", "--quiet", "-m", "main"]);
        let main = CommitSha(git(&live, &dir, &["rev-parse", "HEAD"]));
        // The head the branch is on holds an older drawing of `thread`.
        fs::write(dir.join("screens/thread.txt"), "old\n").unwrap();
        // A drawing only the branch has; regenerating removes it.
        fs::write(dir.join("screens/gone.txt"), "branch only\n").unwrap();
        git(&live, &dir, &["add", "screens"]);
        git(&live, &dir, &["commit", "--quiet", "-am", "branch"]);
        let worktree = Worktree {
            path: dir.clone(),
            branch: "yard/t-1".to_string(),
        };
        assert!(live.differ_from(&worktree, &main).unwrap().is_empty());

        fs::write(dir.join("screens/home.txt"), "branch\n").unwrap();
        fs::write(dir.join("screens/thread.txt"), "main\n").unwrap();
        fs::remove_file(dir.join("screens/about.txt")).unwrap();
        fs::remove_file(dir.join("screens/gone.txt")).unwrap();
        fs::write(dir.join("screens/new.txt"), "new\n").unwrap();

        let mut differ = live.differ_from(&worktree, &main).unwrap();
        differ.sort();

        assert_eq!(
            differ,
            ["screens/about.txt", "screens/home.txt", "screens/new.txt"]
        );
        let unknown = CommitSha("0".repeat(40));
        assert!(live.differ_from(&worktree, &unknown).is_err());
        let _ = fs::remove_dir_all(&root);
    }

    /// A reviewer's untracked nested repository is deleted too: one `-f`
    /// would leave it and the worktree dirty.
    #[test]
    fn a_stray_nested_repository_is_deleted() {
        let root = crate::testing::temp_path("live-git-strays-nested");
        let _ = fs::remove_dir_all(&root);
        let dir = root.join("t-1");
        fs::create_dir_all(&dir).unwrap();
        let live = LiveGit::new(root.join("clones"), root.join("worktrees"));
        git(&live, &dir, &["init", "--quiet", "-b", "yard/t-1"]);
        git(&live, &dir, &["config", "user.name", "yard test"]);
        git(
            &live,
            &dir,
            &["config", "user.email", "yard-test@example.invalid"],
        );
        git(&live, &dir, &["config", "commit.gpgsign", "false"]);
        fs::write(dir.join("lib.rs"), "fn widget() {}\n").unwrap();
        git(&live, &dir, &["add", "lib.rs"]);
        git(&live, &dir, &["commit", "--quiet", "-m", "first"]);
        let head = CommitSha(git(&live, &dir, &["rev-parse", "HEAD"]));
        let worktree = Worktree {
            path: dir.clone(),
            branch: "yard/t-1".to_string(),
        };
        let nested = dir.join("scratch");
        fs::create_dir_all(&nested).unwrap();
        git(&live, &nested, &["init", "--quiet"]);
        fs::write(nested.join("a"), "x\n").unwrap();

        let strays = live.discard_strays(&worktree, &head).unwrap();

        assert_eq!(strays.len(), 1, "{strays:?}");
        assert!(!nested.exists());
        assert!(!live.changed(&worktree).unwrap());
        let _ = fs::remove_dir_all(&root);
    }
}
