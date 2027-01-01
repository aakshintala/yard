//! The real git adapter: runs the `git` binary.
//!
//! Each repo `owner/name` has a clone at `<clones>/owner/name` with an `origin`
//! remote. A ticket's worktree is `<worktrees>/owner/name/t-<n>` on branch
//! `yard/t-<n>`.

use std::ffi::{OsStr, OsString};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread;
use std::time::Duration;

use super::{
    DirFile, EmptyPush, FileLines, FollowUp, Git, Located, MergeMain, MergeTree, Migrations,
    MovedLines, OnMain, PatchCommit, RENUMBER_MESSAGE, Remerged, Renumber, Renumbered, Resolution,
    Start, Undone, WIP_SUBJECT, WIP_TRAILER, WorkflowFile, WorkflowFiles, Worktree, WorktreeState,
    closed_ref, kept_ref, migrations, wip_ref,
};
use crate::ports::PortError;
use crate::types::{CommitSha, TicketId};

pub(crate) mod bundle;
mod clear;
pub(crate) mod clones;
mod diff;
mod jobs;
mod pack;
mod patch;
mod plumbing;
mod port;
mod renumber;
mod saves;
mod strays;

pub(crate) use pack::TreeEntry;

const REMOTE: &str = "origin";
/// The most bytes of the branch's work [`GitPort::uncommitted`] gives.
const UNCOMMITTED_MAX: usize = 60 * 1024;

/// What `commit` says when the job left nothing to commit.
pub(crate) const NOTHING_TO_COMMIT: &str = "nothing to commit";

#[derive(Clone)]
pub struct LiveGit {
    /// Root of the clones: `<clones>/owner/name`.
    pub(crate) clones: PathBuf,
    /// Root of the lane worktrees: `<worktrees>/owner/name/t-<n>`.
    pub(crate) worktrees: PathBuf,
    /// The default branch merged into every lane.
    pub(crate) main: String,
    /// The longest any one git command may run.
    pub(crate) timeout: Duration,
    /// The yard config the worktrees' credential helper reads. A check runs
    /// with a clean environment, so the helper is given the path on its
    /// command line. `yardd` sets the config it was started with; `None`
    /// by default, which leaves the helper to its environment.
    pub credential_config: Option<PathBuf>,
    /// The helper asks `yardd` on the config's socket (`credential
    /// --socket`), whatever `[client] url` or `YARD_URL` say: set for
    /// `yardd`'s own git, which holds no token the network API takes.
    pub credential_socket: bool,
    /// The `yard` binary the helper runs, by absolute path: a check's `PATH`
    /// need not hold yard's directory. `None` runs `yard` by name.
    pub yard: Option<PathBuf>,
    /// On a host other than `yardd`'s: the network API's address. Every git
    /// process gets it as `YARD_URL`, with no `YARD_CONFIG`, and the helper
    /// is given no config path.
    pub(crate) url: Option<String>,
    /// The lane's token, as `YARD_TOKEN` (beside `url` when there is one);
    /// never a worker's own.
    pub(crate) token: Option<String>,
    /// A GitHub token for the one fetch of a tools commit or the skills pack, as
    /// `YARD_GIT_TOKEN` in each git process this adapter starts: `yard
    /// credential` answers git with it and asks `yardd` for nothing.
    pub(crate) github_token: Option<String>,
    /// The `user.name` and `user.email` yard's git config carries, read from
    /// the host's global or system git config when the adapter is made.
    pub(crate) identity: Vec<(&'static str, String)>,
}

/// The `yard` CLI that git's credential helper runs. yardd wires the
/// adapters with its own path, for `yardd supervise`, but `credential` is a
/// `yard` command, so the helper runs the `yard` beside it.
pub(crate) fn cli_binary(exe: &Path) -> PathBuf {
    match exe.file_name().is_some_and(|name| name == "yardd") {
        true => exe.with_file_name("yard"),
        false => exe.to_path_buf(),
    }
}

/// yard's own git config, under the clones root. Every git process yard
/// starts reads it as its global config, and no system config, so git asks
/// no helper from the host's own config.
pub(crate) const GLOBAL_CONFIG: &str = ".yard-git/config";

/// The transports a git process of yard's may use: a local path and https.
/// ssh would sign in with the host's own key or agent, whose permissions are
/// no lane token's.
const ALLOWED_PROTOCOLS: &str = "file:https";

/// The file in a worktree's own git dir that holds the save a reroot kept
/// aside for the next job (`restore_saved`). Never in the tree, so no
/// commit or save takes it, and it goes with the worktree.
const KEPT_SAVE: &str = "yard-kept-save";

/// Where a worktree is made while saved files are laid over it, beside its
/// real path, which it takes by a move once they are.
fn restoring(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".restoring");
    path.with_file_name(name)
}

/// Where the clone locks are kept, below the clones root: `owner/name`
/// under it. A repo owner cannot start with a dot, so it names no clone.
const LOCKS: &str = ".yard-locks";

/// A held clone lock, released when dropped.
///
/// It is unlocked explicitly, not left to closing the file: a process
/// spawned on another thread holds a copy of every open file until its exec
/// closes them, and a lock stays held until the last copy closes.
struct CloneLock(File);

impl Drop for CloneLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

struct Output {
    success: bool,
    /// `None` when git was killed by a signal.
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

impl Output {
    fn failure<S: AsRef<OsStr>>(&self, args: &[S]) -> PortError {
        failed(format!("{} failed: {}", describe(args), self.stderr.trim()))
    }
}

/// An empty file that is already unlinked, so it cannot outlive the call.
fn capture_file(shown: &str) -> Result<File, PortError> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let path = std::env::temp_dir().join(format!(
        "yard-git-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|error| failed(format!("{shown}: cannot capture output: {error}")))?;
    let _ = fs::remove_file(&path);
    Ok(file)
}

fn duplicate(file: &File, shown: &str) -> Result<Stdio, PortError> {
    file.try_clone()
        .map(Stdio::from)
        .map_err(|error| failed(format!("{shown}: cannot capture output: {error}")))
}

fn read_all(file: File) -> String {
    String::from_utf8_lossy(&read_bytes(file)).into_owned()
}

fn read_bytes(mut file: File) -> Vec<u8> {
    let mut bytes = Vec::new();
    let _ = file.seek(SeekFrom::Start(0));
    let _ = file.read_to_end(&mut bytes);
    bytes
}

fn describe<S: AsRef<OsStr>>(args: &[S]) -> String {
    let words: Vec<_> = args
        .iter()
        .map(|arg| arg.as_ref().to_string_lossy())
        .collect();
    format!("git {}", words.join(" "))
}

fn path_text(path: &Path) -> Result<&str, PortError> {
    path.to_str()
        .ok_or_else(|| failed(format!("{} is not UTF-8", path.display())))
}

fn failed(message: String) -> PortError {
    PortError::Failed {
        port: "git",
        message,
    }
}

/// `owner/name` as a relative path, refusing anything that could leave the root.
pub(crate) fn repo_path(repo: &str) -> Result<PathBuf, PortError> {
    let parts: Vec<&str> = repo.split('/').collect();
    let plain = |part: &&str| {
        !part.is_empty()
            && *part != "."
            && *part != ".."
            && part
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
    };
    if parts.len() != 2 || !parts.iter().all(plain) {
        return Err(failed(format!(
            "`{repo}` is not a repo (expected owner/name)"
        )));
    }
    Ok(PathBuf::from(parts[0]).join(parts[1]))
}

impl LiveGit {
    /// Whether `git worktree list --porcelain` in `clone` names `path`.
    fn registered(&self, clone: &Path, path: &Path) -> Result<bool, PortError> {
        let list = self.git(clone, &["worktree", "list", "--porcelain"])?;
        let path = real(path);
        Ok(list
            .lines()
            .filter_map(|line| line.strip_prefix("worktree "))
            .any(|listed| real(Path::new(listed)) == path))
    }

    /// What would stop a lane fetching, committing or pushing in `repo`'s
    /// clone, as far as reading can tell: no clone, an `origin` that cannot
    /// be listed or has no branch `main` (the repo's base branch), or no
    /// `user.name` or `user.email` to commit as.
    pub(crate) fn check_clone(&self, repo: &str) -> Result<(), PortError> {
        let clone = self.clones.join(repo_path(repo)?);
        if !clone.is_dir() {
            return Err(failed(format!(
                "{}: no clone of {repo} with an origin remote",
                clone.display()
            )));
        }
        let head = format!("refs/heads/{}", self.main);
        let listed = self.git(&clone, &["ls-remote", "--heads", "origin", &head])?;
        if !(listed.lines()).any(|l| l.split_whitespace().nth(1) == Some(&head)) {
            return Err(failed(format!("{}: origin has no {head}", clone.display())));
        }
        for key in ["user.name", "user.email"] {
            if self
                .git(&clone, &["config", key])
                .unwrap_or_default()
                .is_empty()
            {
                return Err(failed(format!(
                    "{}: no git {key} to commit as",
                    clone.display()
                )));
            }
        }
        Ok(())
    }

    /// Whether `repo`'s clone tracks a file called `file`, in any directory,
    /// on the base branch as last fetched.
    pub(crate) fn tracks(&self, repo: &str, file: &str) -> Result<bool, PortError> {
        let clone = self.clones.join(repo_path(repo)?);
        let base = format!("refs/remotes/origin/{}", self.main);
        let listed = self.git(&clone, &["ls-tree", "-r", "-z", "--name-only", &base])?;
        Ok((listed.split('\0')).any(|path| Path::new(path).file_name() == Some(file.as_ref())))
    }

    /// Whether `path`, with symlinks resolved, is inside the worktree root.
    fn inside_root(&self, path: &Path) -> Result<bool, PortError> {
        let root = fs::canonicalize(&self.worktrees)
            .map_err(|error| failed(format!("{}: {error}", self.worktrees.display())))?;
        Ok(real(path).starts_with(root))
    }
}

/// `path` with symlinks resolved, or as given when it cannot be.
fn real(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Write yard's global git config to `file`, unless it is already exactly
/// that: the helper, GitHub's ssh addresses rewritten to https, and the
/// host's own `user.name` and `user.email`, which a commit needs and which
/// run nothing. The file is read each time, since a job may have edited it;
/// a changed or missing one, or one that is not a plain file, is replaced by
/// a temp file renamed over it, so git never reads half of it.
fn write_global_config(
    file: &Path,
    helper: &str,
    identity: &[(&'static str, String)],
) -> std::io::Result<()> {
    let quote = |value: &str| format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""));
    let mut text = format!(
        "# Written by yard. Git reads this in place of the host's global config, and\n\
         # no system config, so the only helper it asks for github.com is yard's.\n\
         [credential \"https://github.com\"]\n\thelper =\n\thelper = {}\n\tuseHttpPath = true\n\
         [url \"https://github.com/\"]\n\tinsteadOf = git@github.com:\n\
         \tinsteadOf = ssh://git@github.com/\n",
        quote(helper)
    );
    if !identity.is_empty() {
        text += "[user]\n";
        for (key, value) in identity {
            text += &format!("\t{key} = {}\n", quote(value));
        }
    }
    let plain = fs::symlink_metadata(file).is_ok_and(|meta| meta.is_file());
    if plain && fs::read_to_string(file).is_ok_and(|current| current == text) {
        return Ok(());
    }
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir)?;
    }
    static COUNT: AtomicU32 = AtomicU32::new(0);
    let n = COUNT.fetch_add(1, Ordering::Relaxed);
    let temp = file.with_extension(format!("{}.{n}.tmp", std::process::id()));
    fs::write(&temp, &text)?;
    if let Err(error) = fs::rename(&temp, file) {
        let _ = fs::remove_file(&temp);
        return Err(error);
    }
    Ok(())
}

/// The host's git identity, `user.name` and `user.email`, from its global
/// config or else its system one, read once per process.
fn host_identity() -> &'static [(&'static str, String)] {
    static IDENTITY: OnceLock<Vec<(&'static str, String)>> = OnceLock::new();
    IDENTITY.get_or_init(|| {
        let read = |scope: &str, key: &str| {
            let output = Command::new("git")
                .args(["config", scope, "--get", key])
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .output()
                .ok()?;
            let value = String::from_utf8(output.stdout).ok()?;
            let value = value.trim_end_matches('\n');
            (output.status.success() && !value.is_empty()).then(|| value.to_string())
        };
        ["name", "email"]
            .into_iter()
            .filter_map(|key| {
                let full = format!("user.{key}");
                let value = read("--global", &full).or_else(|| read("--system", &full))?;
                Some((key, value))
            })
            .collect()
    })
}

/// The `user.email` of this host's git identity, which `yardd`'s commits carry.
pub(crate) fn host_email() -> Option<String> {
    let email = host_identity().iter().find(|(key, _)| *key == "email")?;
    Some(email.1.clone())
}

/// The git config key of the credential helper for GitHub.
const CREDENTIAL_HELPER: &str = "credential.https://github.com.helper";
/// Makes git send the repo path to the helper.
const USE_HTTP_PATH: &str = "credential.https://github.com.useHttpPath";

/// Git names a file as `a/b`, whatever `./a//b` the caller wrote: ask for and
/// compare that form. A path with a `..` names no file of the tree: it gives
/// the empty string, which no caller finds, and not another file's path.
fn git_path(path: &str) -> String {
    let mut names = Vec::new();
    for part in std::path::Path::new(path).components() {
        match part {
            std::path::Component::Normal(name) => names.extend(name.to_str()),
            std::path::Component::ParentDir => return String::new(),
            _ => {}
        }
    }
    names.join("/")
}

/// Delete what every harness keeps on this host of the sessions run in the
/// worktree at `path`, as this process's user: Claude Code's session files,
/// and Fiber's sessions through its hub. A lane's author session is resumed
/// only in its worktree, and after-merge removes both
/// (`docs/design/pipeline.md`, section 4). The session log in the store is
/// the record that is kept. None kept is nothing to delete. `var` reads the
/// environment.
fn forget_sessions(path: &Path, var: &dyn Fn(&str) -> Option<String>) -> Result<(), PortError> {
    for driver in harness::Driver::NAMES
        .iter()
        .filter_map(|n| harness::Driver::named(n))
    {
        driver.forget_sessions(path, var).map_err(failed)?;
    }
    Ok(())
}

#[cfg(test)]
mod forget_sessions_tests {
    use super::*;

    #[test]
    fn a_removed_worktrees_session_files_go_and_no_others() {
        let home = crate::testing::TempDir::new("forget-sessions", "home");
        let var = |name: &str| (name == "HOME").then(|| home.display().to_string());
        let projects = home.join(".claude/projects");
        let ours = projects.join("-w-t-7");
        let other = projects.join("-w-t-8");
        for dir in [&ours, &other] {
            fs::create_dir_all(dir).unwrap();
            fs::write(dir.join("s.jsonl"), "{}").unwrap();
        }
        forget_sessions(Path::new("/w/t-7"), &var).unwrap();
        assert!(!ours.exists());
        assert!(other.join("s.jsonl").exists());
        // Nothing kept is nothing to delete.
        forget_sessions(Path::new("/w/t-9"), &var).unwrap();
    }
}

#[cfg(test)]
mod tests;
