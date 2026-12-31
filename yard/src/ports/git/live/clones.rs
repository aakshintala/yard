//! Making and removing a repo's clone at `<clones>/owner/name`
//! (`docs/design/repo-add.md`, section 8). A clone is made under a temporary
//! name beside its place and renamed when whole, under the clone's lock. A
//! token reaches git only as `LiveGit::github_token`, in its environment.

use std::ffi::OsStr;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::{LiveGit, failed, real, repo_path};
use crate::ports::PortError;

/// Ends the temporary name of a clone being made or removed. `~` is in no
/// repo's name, so such a directory is never listed as a clone.
pub(crate) const UNFINISHED: char = '~';

/// Where GitHub serves `repo`, with no credential in the address.
pub(crate) fn github_origin(repo: &str) -> String {
    format!("https://github.com/{repo}.git")
}

impl LiveGit {
    /// Clone `repo` from `origin`. A clone already there with that origin is
    /// left as it is and is `Ok`; anything else there is refused and left
    /// alone.
    pub(crate) fn make_clone(&self, repo: &str, origin: &str) -> Result<(), PortError> {
        self.make_clone_by(OsStr::new("git"), repo, origin)
    }

    /// [`LiveGit::make_clone`] running `program` as git.
    pub(super) fn make_clone_by(
        &self,
        program: &OsStr,
        repo: &str,
        origin: &str,
    ) -> Result<(), PortError> {
        let relative = repo_path(repo)?;
        let _lock = self.lock_clone(&relative)?;
        let clone = self.clones.join(&relative);
        let making = unfinished(&clone, "making");
        discard(&making)?;
        discard(&unfinished(&clone, "removing"))?;
        if clone.symlink_metadata().is_ok() {
            return self.check_origin(program, &clone, origin);
        }
        let owner = clone.parent().unwrap_or(&self.clones);
        fs::create_dir_all(owner).map_err(|error| at(owner, error))?;
        let args = [
            OsStr::new("clone"),
            OsStr::new("--quiet"),
            OsStr::new("--"),
            OsStr::new(origin),
            making.as_os_str(),
        ];
        let made = self
            .git_by(program, owner, &args)
            .and_then(|_| fs::rename(&making, &clone).map_err(|error| at(&clone, error)));
        if made.is_err() {
            discard(&making)?;
        }
        made
    }

    /// `Ok` when `clone` is a clone of `origin`. The address it has is not
    /// shown: one written by hand may carry a credential.
    fn check_origin(&self, program: &OsStr, clone: &Path, origin: &str) -> Result<(), PortError> {
        if !clone.join(".git").exists() {
            return Err(failed(format!(
                "{} exists and is not a clone: it is left alone",
                clone.display()
            )));
        }
        let args = ["config", "--local", "--get", "remote.origin.url"].map(OsStr::new);
        let have = self.git_by(program, clone, &args).unwrap_or_default();
        if plain_origin(&have) != plain_origin(origin) {
            return Err(failed(format!(
                "{} is a clone with another origin than {origin}: it is left alone",
                clone.display()
            )));
        }
        Ok(())
    }

    /// Remove `repo`'s clone; none there is `Ok`. Refused while the repo has
    /// a worktree on this host.
    pub(crate) fn remove_clone(&self, repo: &str) -> Result<(), PortError> {
        let relative = repo_path(repo)?;
        let _lock = self.lock_clone(&relative)?;
        let clone = self.clones.join(&relative);
        discard(&unfinished(&clone, "making"))?;
        let removing = unfinished(&clone, "removing");
        discard(&removing)?;
        if clone.symlink_metadata().is_err() {
            return Ok(());
        }
        if !clone.join(".git").exists() {
            return Err(failed(format!(
                "{} is not a clone: it is left alone",
                clone.display()
            )));
        }
        if let Some(worktree) = self.a_worktree_of(&relative, &clone)? {
            return Err(failed(format!(
                "{repo} has a worktree on this host: {}",
                worktree.display()
            )));
        }
        fs::rename(&clone, &removing).map_err(|error| at(&clone, error))?;
        discard(&removing)
    }

    /// A worktree of the repo at `relative`: a directory under its worktrees
    /// root, or one its clone lists anywhere else.
    fn a_worktree_of(&self, relative: &Path, clone: &Path) -> Result<Option<PathBuf>, PortError> {
        let root = self.worktrees.join(relative);
        match fs::read_dir(&root) {
            Ok(entries) => {
                for entry in entries {
                    let path = entry.map_err(|error| at(&root, error))?.path();
                    if path.is_dir() {
                        return Ok(Some(path));
                    }
                }
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(at(&root, error)),
        }
        let list = self.git(clone, &["worktree", "list", "--porcelain"])?;
        let main = real(clone);
        Ok(list
            .lines()
            .filter_map(|line| line.strip_prefix("worktree "))
            .map(PathBuf::from)
            .find(|path| path.exists() && real(path) != main))
    }

    /// [`LiveGit::git`] running `program` as git.
    fn git_by(&self, program: &OsStr, dir: &Path, args: &[&OsStr]) -> Result<String, PortError> {
        let mut command = Command::new(program);
        command.args(["-c", "core.fsync=committed", "-c", "core.fsyncMethod=batch"]);
        command.arg("-C").arg(dir).args(args);
        let verb = args
            .first()
            .map_or_else(Default::default, |a| a.to_string_lossy());
        let output = self.run_command(command, &format!("git {verb}"), &[])?;
        match output.success {
            true => Ok(output.stdout.trim().to_string()),
            false => Err(output.failure(args)),
        }
    }
}

/// The temporary directory beside `clone` for what is being done to it.
fn unfinished(clone: &Path, doing: &str) -> PathBuf {
    let mut name = clone.file_name().unwrap_or_default().to_os_string();
    name.push(format!("{UNFINISHED}{doing}"));
    clone.with_file_name(name)
}

/// Delete what is at `path`, if anything.
fn discard(path: &Path) -> Result<(), PortError> {
    match fs::remove_dir_all(path) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(at(path, error)),
        _ => Ok(()),
    }
}

fn at(path: &Path, error: std::io::Error) -> PortError {
    failed(format!("{}: {error}", path.display()))
}

/// One form for the addresses that name the same repo: GitHub's ssh forms as
/// https, and no `.git` or `/` at the end.
fn plain_origin(url: &str) -> String {
    let url = ["git@github.com:", "ssh://git@github.com/"]
        .iter()
        .find_map(|ssh| url.strip_prefix(ssh))
        .map_or_else(
            || url.to_string(),
            |repo| format!("https://github.com/{repo}"),
        );
    let url = url.trim_end_matches('/');
    url.strip_suffix(".git").unwrap_or(url).to_string()
}
