//! The clamp of the file-size ceilings after a merge of main (t-896;
//! `docs/design/pipeline.md` section 5, "A merge of main changed the
//! ceilings file"): [`Git::clamp_ceilings`] for [`LiveGit`].

use super::*;
use crate::ports::git::{CEILINGS_FILE, CLAMP_SCRIPT};

/// The message of a clamp that lands on top of a job's commits.
const CLAMP_MESSAGE: &str = "t-896: clamp the file-size ceilings after the merge of main";

impl LiveGit {
    pub(super) fn clamp_ceilings_in(
        &self,
        worktree: &Worktree,
        merge: &CommitSha,
    ) -> Result<Option<CommitSha>, PortError> {
        let path = &worktree.path;
        let head = self.head(path)?;
        // The merge is the head, amended, or a job's commits follow it and
        // the clamp is a commit of its own on top (t-896).
        let on_top = &head != merge;
        if !path.join(CLAMP_SCRIPT).is_file()
            || (on_top && !self.contains(path, &merge.0, &head.0)?)
        {
            return Ok(None);
        }
        let [first, main] = &self.parents(worktree, merge)?[..] else {
            return Ok(None);
        };
        if self.changed(worktree)? {
            return Ok(None);
        }
        let args = ["diff", "--quiet", &first.0, &merge.0, "--", CEILINGS_FILE];
        if self.run(path, &args)?.success {
            return Ok(None);
        }
        let mut command = Command::new("bash");
        command
            .arg(CLAMP_SCRIPT)
            .arg(".")
            .arg(&main.0)
            .current_dir(path);
        let ran = self.run_command(command, &format!("bash {CLAMP_SCRIPT}"), &[])?;
        let status = self.run(path, &["status", "--porcelain", "--untracked-files=all"])?;
        let status = status.stdout;
        let only_ceilings = status
            .lines()
            .all(|line| line.get(3..) == Some(CEILINGS_FILE));
        if !ran.success || !only_ceilings {
            // The script failed or wrote elsewhere: the merge stays as git
            // made it, and file-size.sh judges it as before.
            self.git(path, &["reset", "--quiet", "--hard", &head.0])?;
            self.git(path, &["clean", "--quiet", "--force", "-d"])?;
            return Ok(None);
        }
        if status.trim().is_empty() {
            return Ok(None);
        }
        let amend = || -> Result<(), PortError> {
            self.git(path, &["add", "--", CEILINGS_FILE])?;
            match on_top {
                false => self.git(path, &["commit", "--quiet", "--amend", "--no-edit"])?,
                true => self.git(path, &["commit", "--quiet", "-m", CLAMP_MESSAGE])?,
            };
            Ok(())
        };
        if let Err(error) = amend() {
            let _ = self.run(path, &["reset", "--quiet", "--hard", &head.0]);
            return Err(error);
        }
        Ok(Some(self.head(path)?))
    }
}
