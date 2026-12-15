//! The real git adapter: runs the `git` binary.
//!
//! Each repo `owner/name` has a clone at `<clones>/owner/name` with an `origin`
//! remote. A ticket's worktree is `<worktrees>/owner/name/t-<n>` on branch
//! `yard/t-<n>`.

use std::ffi::{OsStr, OsString};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use super::{
    FollowUp, Git, Located, MergeMain, MergeTree, Migrations, RENUMBER_MESSAGE, Remerged, Renumber,
    Renumbered, Resolution, Start, Undone, WIP_SUBJECT, WIP_TRAILER, WorkflowFile, WorkflowFiles,
    Worktree, WorktreeState, closed_ref, migrations, wip_ref,
};
use crate::ports::PortError;
use crate::types::{CommitSha, TicketId};

pub mod bundle;
mod clear;
mod strays;

const REMOTE: &str = "origin";
/// The most bytes of the branch's work [`GitPort::uncommitted`] gives.
const UNCOMMITTED_MAX: usize = 60 * 1024;

/// What `commit` says when the job left nothing to commit.
pub const NOTHING_TO_COMMIT: &str = "nothing to commit";

#[derive(Clone)]
pub struct LiveGit {
    /// Root of the clones: `<clones>/owner/name`.
    pub clones: PathBuf,
    /// Root of the lane worktrees: `<worktrees>/owner/name/t-<n>`.
    pub worktrees: PathBuf,
    /// The default branch merged into every lane.
    pub main: String,
    /// The longest any one git command may run.
    pub timeout: Duration,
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
    pub url: Option<String>,
    /// The lane's token, as `YARD_TOKEN` (beside `url` when there is one);
    /// never a worker's own.
    pub token: Option<String>,
    /// A GitHub token for the one fetch of a tools commit, as
    /// `YARD_GIT_TOKEN` in each git process this adapter starts: `yard
    /// credential` answers git with it and asks `yardd` for nothing.
    pub github_token: Option<String>,
    /// The `user.name` and `user.email` yard's git config carries, read from
    /// the host's global or system git config when the adapter is made.
    pub identity: Vec<(&'static str, String)>,
}

/// The `yard` CLI that git's credential helper runs. yardd wires the
/// adapters with its own path, for `yardd supervise`, but `credential` is a
/// `yard` command, so the helper runs the `yard` beside it.
pub fn cli_binary(exe: &Path) -> PathBuf {
    match exe.file_name().is_some_and(|name| name == "yardd") {
        true => exe.with_file_name("yard"),
        false => exe.to_path_buf(),
    }
}

/// yard's own git config, under the clones root. Every git process yard
/// starts reads it as its global config, and no system config, so git asks
/// no helper from the host's own config.
pub const GLOBAL_CONFIG: &str = ".yard-git/config";

/// The transports a git process of yard's may use: a local path and https.
/// ssh would sign in with the host's own key or agent, whose permissions are
/// no lane token's.
const ALLOWED_PROTOCOLS: &str = "file:https";

impl LiveGit {
    /// An adapter with `main` as the default branch and a 10-minute timeout.
    pub fn new(clones: impl Into<PathBuf>, worktrees: impl Into<PathBuf>) -> LiveGit {
        LiveGit {
            clones: clones.into(),
            worktrees: worktrees.into(),
            main: "main".to_string(),
            timeout: Duration::from_secs(600),
            credential_config: None,
            credential_socket: false,
            yard: None,
            url: None,
            token: None,
            github_token: None,
            identity: host_identity().to_vec(),
        }
    }

    /// `$YARD_CONFIG`, made absolute: the config a worker's helper reads
    /// when the worker reaches `yardd` by its socket. `yardd`'s own git
    /// never reads it: it has the config it was started with.
    pub fn credential_config_from_env() -> Option<PathBuf> {
        std::env::var_os("YARD_CONFIG")
            .filter(|path| !path.is_empty())
            .and_then(|path| std::path::absolute(path).ok())
    }

    /// Make sure `repo`'s clone holds `commit`, fetching `origin` with this
    /// adapter's credentials when it does not: the helper and the lane
    /// token every other git command of a host runs with, so a clone that
    /// keeps no credential of its own can still take a commit merged since
    /// its last fetch. What a tools deploy reads before it lists the tree
    /// (`docs/design/worker.md`, section 9).
    pub fn have_commit(&self, repo: &str, commit: &str) -> Result<(), PortError> {
        if commit.is_empty() || !commit.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(failed(format!("{commit:?} is not a commit")));
        }
        let relative = repo_path(repo)?;
        let clone = self.clones.join(&relative);
        let object = format!("{commit}^{{commit}}");
        if self
            .git(&clone, &["cat-file", "-e", object.as_str()])
            .is_ok()
        {
            return Ok(());
        }
        let _clone = self.lock_clone(&relative)?;
        self.git(&clone, &["fetch", "--quiet", REMOTE])?;
        Ok(())
    }

    /// Whether yard's git config carries both `user.name` and `user.email`,
    /// which a commit in a worktree needs: those come only from the host's
    /// global or system git config, not from any clone's own.
    pub fn check_host_identity(&self) -> Result<(), PortError> {
        for key in ["name", "email"] {
            if !self.identity.iter().any(|(have, _)| *have == key) {
                return Err(failed(format!(
                    "no git user.{key} to commit as: set it with \
                     `git config --global user.{key} <value>`"
                )));
            }
        }
        Ok(())
    }

    /// The git credential helper for GitHub in a lane's worktree. On a host
    /// that reaches `yardd` by URL it takes no config: `YARD_URL` names it.
    fn credential_helper(&self) -> String {
        let quote = |path: &Path| format!("'{}'", path.to_string_lossy().replace('\'', "'\\''"));
        let yard = self.yard.as_deref().map_or("yard".to_string(), quote);
        match (&self.url, &self.credential_config) {
            (None, Some(config)) => {
                let socket = if self.credential_socket {
                    " --socket"
                } else {
                    ""
                };
                format!("!{yard} --config {} credential{socket}", quote(config))
            }
            _ => format!("!{yard} credential"),
        }
    }

    /// What every git process yard starts runs with, a job's and the
    /// conductor's (identities.md, ticket 7): `GIT_CONFIG_NOSYSTEM=1` and
    /// `GIT_CONFIG_GLOBAL` naming yard's own file, whose only helper for
    /// `github.com` is `yard credential`; `GIT_ALLOW_PROTOCOL=file:https`, so
    /// no ssh key or agent of the host signs in (the file rewrites GitHub's
    /// ssh addresses to https); and no inherited `GIT_CONFIG_COUNT`,
    /// `GIT_CONFIG_PARAMETERS` or `GIT_ASKPASS`, which would add a helper or
    /// an answer after the file. The file is rewritten here whenever it
    /// differs from what yard writes, so a job's edit lasts until the next
    /// git process at most. On a host reached by URL, also `YARD_URL`, the
    /// lane's `YARD_TOKEN` and no `YARD_CONFIG`; with a config for the
    /// helper and no URL, no `YARD_URL`. A `None` value removes the
    /// name. When the file cannot be written this is an error: nothing
    /// starts, rather than git running with a file yard did not write.
    pub fn env(&self) -> Result<Vec<(&'static str, Option<OsString>)>, PortError> {
        let file = self.clones.join(GLOBAL_CONFIG);
        write_global_config(&file, &self.credential_helper(), &self.identity)
            .map_err(|error| failed(format!("{}: {error}", file.display())))?;
        let mut env = vec![
            ("GIT_CONFIG_NOSYSTEM", Some(OsString::from("1"))),
            ("GIT_CONFIG_GLOBAL", Some(file.into_os_string())),
            (
                "GIT_ALLOW_PROTOCOL",
                Some(OsString::from(ALLOWED_PROTOCOLS)),
            ),
            ("GIT_CONFIG_COUNT", None),
            ("GIT_CONFIG_PARAMETERS", None),
            ("GIT_ASKPASS", None),
        ];
        match (&self.url, &self.credential_config) {
            (Some(url), _) => {
                env.push(("YARD_URL", Some(url.into())));
                env.push(("YARD_CONFIG", None));
            }
            // The helper is given its config: it reaches `yardd` as that
            // config says, never at a `YARD_URL` in `yardd`'s own
            // environment, where it would have no token that works.
            (None, Some(_)) => env.push(("YARD_URL", None)),
            (None, None) => {}
        }
        // The lane's token goes out on either transport: a worker that
        // reaches `yardd` by socket holds none of its own, so the helper
        // authenticates only with the one it is given.
        if self.url.is_some() || self.token.is_some() {
            env.push(("YARD_TOKEN", self.token.as_ref().map(OsString::from)));
        }
        // Always set or removed, so a job's own value never reaches the
        // helper of a call that carries none.
        env.push((
            "YARD_GIT_TOKEN",
            self.github_token.as_ref().map(OsString::from),
        ));
        Ok(env)
    }

    /// Make git ask yardd for each GitHub token, so a lane holds none that
    /// outlives it (identities.md, section 5). The settings are the
    /// worktree's own: the clone's config is every lane's. Run on every
    /// launch, for a worktree made by an older yard or cut short, and
    /// repeatable. `extensions.worktreeConfig` is the clone's, so it is
    /// written under the clone's lock; the rest is the worktree's alone.
    fn set_credentials(&self, relative: &Path, clone: &Path, path: &Path) -> Result<(), PortError> {
        let extension = ["config", "--get", "extensions.worktreeConfig"];
        if self.git(clone, &extension).unwrap_or_default() != "true" {
            let _clone = self.lock_clone(relative)?;
            self.git(clone, &["config", "extensions.worktreeConfig", "true"])?;
        }
        self.set_worktree_credentials(path)
    }

    fn set_worktree_credentials(&self, path: &Path) -> Result<(), PortError> {
        let helper = self.credential_helper();
        // The empty value drops any helper set before this one.
        for (key, values) in [
            (CREDENTIAL_HELPER, vec!["", helper.as_str()]),
            (USE_HTTP_PATH, vec!["true"]),
        ] {
            // Exit 5: nothing to unset.
            let unset = ["config", "--worktree", "--unset-all", key];
            let unset = self.run(path, &unset)?;
            if !unset.success && unset.code != Some(5) {
                return Err(unset.failure(&["config", "--unset-all", key]));
            }
            for value in values {
                self.git(path, &["config", "--worktree", "--add", key, value])?;
            }
        }
        Ok(())
    }

    /// Where the ticket's worktree is and the branch it is on: a function of
    /// the repo path and the ticket alone.
    fn located(&self, relative: &Path, ticket: TicketId) -> Worktree {
        Worktree {
            path: self.worktrees.join(relative).join(ticket.to_string()),
            branch: format!("yard/{ticket}"),
        }
    }

    /// The files among `paths` (literal, not patterns) that have a line
    /// matching the extended regex `pattern` in `tree`.
    fn grep_files(
        &self,
        worktree: &Worktree,
        tree: &str,
        pattern: &str,
        paths: &[String],
    ) -> Result<Vec<String>, PortError> {
        let mut args = vec![
            "--literal-pathspecs",
            "grep",
            "-l",
            "-z",
            "-E",
            pattern,
            tree,
            "--",
        ];
        args.extend(paths.iter().map(String::as_str));
        let output = self.run(&worktree.path, &args)?;
        // `git grep` exits 1 when nothing matches.
        if !output.success && output.code != Some(1) {
            return Err(output.failure(&args));
        }
        let prefix = format!("{tree}:");
        Ok(output
            .stdout
            .split('\0')
            .filter(|path| !path.is_empty())
            .map(|path| path.strip_prefix(&prefix).unwrap_or(path).to_string())
            .collect())
    }

    /// How many `=======` lines `path` has in `tree`; 0 when it has no such
    /// file there.
    fn separators(&self, worktree: &Worktree, tree: &str, path: &str) -> Result<usize, PortError> {
        let spec = format!("{tree}:{path}");
        let shown = self.run(&worktree.path, &["show", spec.as_str()])?;
        // A path the tree lacks is a file the parent did not have.
        if !shown.success {
            return Ok(0);
        }
        Ok(shown
            .stdout
            .lines()
            .filter(|line| line.strip_suffix('\r').unwrap_or(line) == "=======")
            .count())
    }

    /// Run `git -C dir args`, returning trimmed stdout or an error carrying stderr.
    fn git<S: AsRef<OsStr>>(&self, dir: &Path, args: &[S]) -> Result<String, PortError> {
        let output = self.run(dir, args)?;
        if output.success {
            Ok(output.stdout.trim().to_string())
        } else {
            Err(output.failure(args))
        }
    }

    fn run<S: AsRef<OsStr>>(&self, dir: &Path, args: &[S]) -> Result<Output, PortError> {
        self.run_env(dir, args, &[])
    }

    /// [`LiveGit::git`] with `env` set for git.
    fn git_env<S: AsRef<OsStr>>(
        &self,
        dir: &Path,
        args: &[S],
        env: &[(&str, &OsStr)],
    ) -> Result<String, PortError> {
        let output = self.run_env(dir, args, env)?;
        if output.success {
            Ok(output.stdout.trim().to_string())
        } else {
            Err(output.failure(args))
        }
    }

    /// [`LiveGit::run`] with `env` set after every inherited `GIT_` name is
    /// removed.
    fn run_env<S: AsRef<OsStr>>(
        &self,
        dir: &Path,
        args: &[S],
        env: &[(&str, &OsStr)],
    ) -> Result<Output, PortError> {
        let shown = describe(args);
        // Output goes to unlinked temp files, not pipes: a hook's background
        // child can inherit them, but nothing here waits for it to let go.
        let (stdout, stderr) = (capture_file(&shown)?, capture_file(&shown)?);
        let mut command = Command::new("git");
        command
            .arg("-C")
            .arg(dir)
            .args(args)
            .stdin(Stdio::null())
            .stdout(duplicate(&stdout, &shown)?)
            .stderr(duplicate(&stderr, &shown)?)
            // Stable messages, and never wait on a credential prompt.
            .env("LC_ALL", "C")
            .env("GIT_TERMINAL_PROMPT", "0");
        for (name, _) in std::env::vars_os() {
            if name.to_string_lossy().starts_with("GIT_") && name != "GIT_TERMINAL_PROMPT" {
                command.env_remove(name);
            }
        }
        for (name, value) in self.env()? {
            match value {
                Some(value) => command.env(name, value),
                None => command.env_remove(name),
            };
        }
        command.envs(env.iter().copied());
        let mut child = command
            .spawn()
            .map_err(|error| failed(format!("{shown}: cannot start git: {error}")))?;
        let deadline = Instant::now() + self.timeout;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(5)),
                Ok(None) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(failed(format!(
                        "{shown}: timed out after {:?}",
                        self.timeout
                    )));
                }
                Err(error) => return Err(failed(format!("{shown}: {error}"))),
            }
        };
        Ok(Output {
            success: status.success(),
            code: status.code(),
            stdout: read_all(stdout),
            stderr: read_all(stderr),
        })
    }

    /// Take the clone's lock, waiting for it. Every command that writes the
    /// clone's shared refs or worktree list holds it: fetch, push, worktree
    /// add, remove and prune. Git refuses a second writer to a ref with
    /// `cannot lock ref` rather than waiting, so two lanes in one clone
    /// queue here instead.
    fn lock_clone(&self, relative: &Path) -> Result<CloneLock, PortError> {
        let path = self.clones.join(LOCKS).join(relative);
        let error = |error: std::io::Error| failed(format!("{}: {error}", path.display()));
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).map_err(error)?;
        }
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)
            .map_err(error)?;
        file.lock().map_err(error)?;
        Ok(CloneLock(file))
    }

    /// The lock of the clone `worktree` belongs to: its repo is the
    /// worktree's path below the root, less the ticket.
    fn lock_clone_of(&self, worktree: &Worktree) -> Result<CloneLock, PortError> {
        self.lock_clone_at(&worktree.path)
    }

    /// The lock of the clone the lane worktree at `path` belongs to.
    fn lock_clone_at(&self, path: &Path) -> Result<CloneLock, PortError> {
        let relative = path
            .strip_prefix(&self.worktrees)
            .ok()
            .and_then(Path::parent)
            .ok_or_else(|| {
                failed(format!(
                    "{} is not a worktree under {}",
                    path.display(),
                    self.worktrees.display()
                ))
            })?;
        self.lock_clone(relative)
    }

    /// Add a detached worktree at `checkout` on the tip of `origin/<base>` as
    /// last fetched, made from the lane worktree at `lane`, for the base run
    /// of a check that holds no slot. Nothing is fetched. Holds the clone's
    /// lock. A `checkout` already there is kept: whoever got the lock first
    /// made it.
    pub fn add_base_worktree(
        &self,
        lane: &Path,
        checkout: &Path,
        base: &str,
    ) -> Result<(), PortError> {
        let _clone = self.lock_clone_at(lane)?;
        if checkout.exists() {
            return Ok(());
        }
        let rev = format!("refs/remotes/{REMOTE}/{base}");
        let checkout = path_text(checkout)?;
        self.git(
            lane,
            &["worktree", "add", "--quiet", "--detach", checkout, &rev],
        )?;
        Ok(())
    }

    /// Make the build slot's checkout at `checkout` ready to build `rev`
    /// (repos.md section 3): a worktree of the clone the lane at `lane`
    /// belongs to, made once, then reset (`git reset --hard`), cleaned
    /// (`git clean -fdx`) and checked out at `rev`, detached. Git rewrites
    /// only the files that differ, so paths never change and file times
    /// change only where content did. Returns once the head is read and is
    /// the commit `rev` names; any step that fails, or another head, is an
    /// error. Nothing is fetched. Holds the clone's lock.
    pub fn ready_slot_checkout(
        &self,
        lane: &Path,
        checkout: &Path,
        rev: &str,
    ) -> Result<CommitSha, PortError> {
        let _clone = self.lock_clone_at(lane)?;
        let want = self.git(
            lane,
            &["rev-parse", "--verify", &format!("{rev}^{{commit}}")],
        )?;
        if !checkout.join(".git").exists() {
            if checkout.exists() {
                fs::remove_dir_all(checkout)
                    .map_err(|error| failed(format!("removing {}: {error}", checkout.display())))?;
            }
            if let Some(parent) = checkout.parent() {
                fs::create_dir_all(parent)
                    .map_err(|error| failed(format!("making {}: {error}", parent.display())))?;
            }
            self.git(lane, &["worktree", "prune"])?;
            let path = path_text(checkout)?;
            self.git(
                lane,
                &["worktree", "add", "--quiet", "--detach", path, &want],
            )?;
        }
        self.git(checkout, &["reset", "--quiet", "--hard"])?;
        // Forced twice: once leaves an untracked directory that holds a Git
        // repository of its own, which a check may have made.
        self.git(checkout, &["clean", "-q", "-f", "-f", "-d", "-x"])?;
        self.git(checkout, &["checkout", "--quiet", "--detach", &want])?;
        let head = self.git(checkout, &["rev-parse", "--verify", "HEAD"])?;
        if head != want {
            return Err(failed(format!(
                "the slot checkout {} is at {head}, not {want} ({rev})",
                checkout.display()
            )));
        }
        Ok(CommitSha(head))
    }

    /// Whether the lane at `lane` lacks the head of `base` as last fetched: the
    /// branch is behind it, so a failed check may be main's fix not yet merged
    /// in. Nothing is fetched, as for [`LiveGit::ready_slot_checkout`].
    pub fn lacks_base(&self, lane: &Path, base: &str) -> Result<bool, PortError> {
        let rev = format!("refs/remotes/{REMOTE}/{base}");
        self.contains(lane, &rev, "HEAD").map(|held| !held)
    }

    /// Remove the worktree at `checkout`, made by [`LiveGit::add_base_worktree`]
    /// from the lane at `lane`, and prune the clone's list of worktrees. A
    /// `checkout` already gone is no error. Holds the clone's lock.
    pub fn remove_base_worktree(&self, lane: &Path, checkout: &Path) -> Result<(), PortError> {
        let _clone = self.lock_clone_at(lane)?;
        if checkout.exists() {
            let checkout = path_text(checkout)?;
            self.git(lane, &["worktree", "remove", "--force", checkout])?;
        }
        self.git(lane, &["worktree", "prune"])?;
        Ok(())
    }

    /// Push exactly `commit` to the branch, so a moving `HEAD` cannot change what is sent.
    ///
    /// A branch that tracks a remote one (see [`Git::worktree_on`]) is pushed
    /// only over the commit the clone last saw there, `origin/<branch>`, and
    /// only as a fast-forward of it. Git checks that lease on the remote as
    /// it updates the ref, so a branch deleted there since is never made
    /// again: the push fails with [`PortError::BranchMissing`].
    fn push_commit(&self, worktree: &Worktree, commit: &CommitSha) -> Result<(), PortError> {
        let _clone = self.lock_clone_of(worktree)?;
        let path = &worktree.path;
        let Some(target) = self.tracked(path, &worktree.branch)? else {
            let refspec = format!("{}:refs/heads/{}", commit.0, worktree.branch);
            self.git(path, &["push", "--quiet", REMOTE, &refspec])?;
            return Ok(());
        };
        let gone = || PortError::BranchMissing {
            port: "git",
            message: format!("the branch `{target}` is not on the remote"),
        };
        let seen = format!("refs/remotes/{REMOTE}/{target}");
        if !self.exists(path, &seen)? {
            return Err(gone());
        }
        let seen = self.git(path, &["rev-parse", &seen])?;
        // The lease would let a push that is not a fast-forward through.
        if !self.contains(path, &seen, &commit.0)? {
            return Err(failed(format!(
                "pushing {} to {target} is not a fast-forward of {seen}",
                commit.0
            )));
        }
        let heads = format!("refs/heads/{target}");
        let lease = format!("--force-with-lease={heads}:{seen}");
        let refspec = format!("{}:{heads}", commit.0);
        let args = ["push", "--quiet", &lease, REMOTE, &refspec];
        let push = self.run(path, &args)?;
        if push.success {
            return Ok(());
        }
        // The lease failed or the push did: say which, for a branch gone
        // from the remote parks the ticket.
        if self
            .git(path, &["ls-remote", "--heads", REMOTE, &heads])?
            .is_empty()
        {
            return Err(gone());
        }
        Err(push.failure(&args))
    }

    /// The commit [`Git::save_wip`] saves: the head when the worktree holds
    /// nothing uncommitted, else a commit of its files on top of the head.
    fn wip_commit(&self, worktree: &Worktree) -> Result<CommitSha, PortError> {
        let path = &worktree.path;
        let head = self.head(path)?;
        if let Some((_, save)) = self.pending_save(path)? {
            // A save a reroot kept aside and no job has laid over yet (or a
            // repair's merge deferred): the worktree's files do not hold it,
            // and a save that left it out would replace the one ref that
            // does. The new save is the worktree's files with it merged in.
            let files = self.snapshot(path, WIP_SUBJECT)?;
            let tree = self.merge_save(path, &files.0, &save)?;
            let message = format!("{WIP_SUBJECT}\n\n{WIP_TRAILER}");
            let args = ["commit-tree", &tree, "-p", &head.0, "-m", &message];
            return self.git(path, &args).map(CommitSha);
        }
        let status = self.git(path, &["status", "--porcelain", "--untracked-files=all"])?;
        Ok(match status.is_empty() {
            true => head,
            false => {
                // A temporary index in the worktree's own git dir, so the
                // worktree's index is never touched.
                let dir = PathBuf::from(self.git(path, &["rev-parse", "--absolute-git-dir"])?);
                let index = dir.join("yard-wip-index");
                let _ = fs::remove_file(&index);
                let env = [("GIT_INDEX_FILE", index.as_os_str())];
                // Starts from the worktree's own index, not the head: a file
                // the job force-added past `.gitignore` is in it, and
                // `add --all` alone would leave it out.
                let real = PathBuf::from(self.git(
                    path,
                    &["rev-parse", "--path-format=absolute", "--git-path", "index"],
                )?);
                let started = match fs::copy(&real, &index) {
                    Ok(_) => Ok(String::new()),
                    Err(_) => self.git_env(path, &["read-tree", "HEAD"], &env),
                };
                let made = started
                    .and_then(|_| self.git_env(path, &["add", "--all"], &env))
                    .and_then(|_| self.git_env(path, &["write-tree"], &env))
                    .and_then(|tree| {
                        let message = format!("{WIP_SUBJECT}\n\n{WIP_TRAILER}");
                        let args = ["commit-tree", &tree, "-p", &head.0, "-m", &message];
                        self.git(path, &args)
                    });
                let _ = fs::remove_file(&index);
                CommitSha(made?)
            }
        })
    }

    /// The commit [`Git::save_closed`] saves: the worktree's files as they
    /// stand, on top of its head.
    #[cfg(test)]
    fn closed_commit_for_test(&self, repo: &str, ticket: TicketId) -> CommitSha {
        let worktree = self.located(&repo_path(repo).unwrap(), ticket);
        self.closed_commit(&worktree, ticket).unwrap()
    }

    fn closed_commit(&self, worktree: &Worktree, ticket: TicketId) -> Result<CommitSha, PortError> {
        let message = format!("yard: {ticket} as it stood when it was closed");
        self.snapshot(&worktree.path, &message)
    }

    /// The paths of the uncommitted files in the worktree at `dir`, untracked
    /// ones included and ignored ones left out.
    fn uncommitted(&self, dir: &Path) -> Result<Vec<String>, PortError> {
        let args = ["status", "--porcelain=v1", "-z", "--untracked-files=all"];
        let output = self.run(dir, &args)?;
        if !output.success {
            return Err(output.failure(&args));
        }
        // `XY path\0`, and a rename or copy adds its old path as the next entry.
        let mut paths = Vec::new();
        let mut entries = output.stdout.split('\0').filter(|entry| !entry.is_empty());
        while let Some(entry) = entries.next() {
            let (status, path) = entry.split_at(entry.len().min(3));
            paths.push(path.to_string());
            if status.starts_with('R') || status.starts_with('C') {
                entries.next();
            }
        }
        Ok(paths)
    }

    /// One commit on top of the head of the worktree at `dir` holding its
    /// files as they stand, untracked ones included and ignored ones left
    /// out, made through a temporary index so the worktree's own index, the
    /// branch and the files do not move.
    fn snapshot(&self, dir: &Path, message: &str) -> Result<CommitSha, PortError> {
        let git_dir = PathBuf::from(self.git(dir, &["rev-parse", "--absolute-git-dir"])?);
        let index = git_dir.join("yard-snapshot-index");
        let own = git_dir.join("index");
        let copied = match own.exists() {
            true => fs::copy(&own, &index).map(drop),
            false => fs::remove_file(&index).or_else(|error| match error.kind() {
                std::io::ErrorKind::NotFound => Ok(()),
                _ => Err(error),
            }),
        };
        copied.map_err(|error| failed(format!("cannot copy {}: {error}", own.display())))?;
        let made = (|| {
            let indexed = |args: &[&str]| {
                let output = self.run_env(dir, args, &[("GIT_INDEX_FILE", index.as_os_str())])?;
                match output.success {
                    true => Ok(output.stdout.trim().to_string()),
                    false => Err(output.failure(args)),
                }
            };
            indexed(&["add", "--all"])?;
            let tree = indexed(&["write-tree"])?;
            let head = self.head(dir)?;
            self.git(dir, &["commit-tree", &tree, "-p", &head.0, "-m", message])
                .map(CommitSha)
        })();
        let _ = fs::remove_file(&index);
        made
    }

    fn head(&self, dir: &Path) -> Result<CommitSha, PortError> {
        self.git(dir, &["rev-parse", "HEAD"]).map(CommitSha)
    }

    /// Whether `ancestor` is in the history of `descendant`, with no fetch.
    fn contains(&self, dir: &Path, ancestor: &str, descendant: &str) -> Result<bool, PortError> {
        let args = ["merge-base", "--is-ancestor", ancestor, descendant];
        // Exit 0 is yes and exit 1 is no. Anything else, such as an unknown
        // commit, is a failure to answer.
        let output = self.run(dir, &args)?;
        match output.code {
            Some(0) => Ok(true),
            Some(1) => Ok(false),
            _ => Err(output.failure(&args)),
        }
    }

    /// [`Git::worktree`], and with `restore` false [`Git::fresh_worktree`]:
    /// the ticket's [`wip_ref`] is then never read, so work a move gave up
    /// does not come back.
    fn make_worktree(
        &self,
        repo: &str,
        ticket: TicketId,
        restore: bool,
    ) -> Result<Worktree, PortError> {
        let relative = repo_path(repo)?;
        let clone = self.clones.join(&relative);
        let Worktree { path, branch } = self.located(&relative, ticket);

        if path.exists() {
            let current = self.git(&path, &["symbolic-ref", "--short", "HEAD"])?;
            if current != branch {
                return Err(failed(format!(
                    "{} is on `{current}`, not `{branch}`",
                    path.display()
                )));
            }
            self.set_credentials(&relative, &clone, &path)?;
            return Ok(Worktree { path, branch });
        }

        let _clone = self.lock_clone(&relative)?;
        // A worktree removed by hand or by a crash leaves an entry that blocks `add`.
        self.git(&clone, &["worktree", "prune"])?;
        let staging = restoring(&path);
        self.clear_staging(&clone, &staging)?;
        self.git(&clone, &["fetch", "--quiet", REMOTE])?;
        let local = format!("refs/heads/{branch}");
        let had_local = self.exists(&clone, &local)?;
        // The remote branch this one pushes to: an imported ticket's branch
        // is not named for the ticket.
        let target = self.upstream(&clone, &branch)?;
        let pushed = format!("refs/remotes/{REMOTE}/{target}");
        let pushed = self.exists(&clone, &pushed)?.then_some(pushed);
        // Work a job left, on this host or another: its commit, and a saved
        // commit of uncommitted files to lay over it. It is read whether or
        // not the local branch exists: a branch that survived a crash, or
        // one `worktree_on` made from the remote branch, has not the saved
        // head.
        let mut floors: Vec<String> = pushed.iter().cloned().collect();
        if had_local {
            floors.push(local.clone());
        }
        let saved = match restore {
            true => self.saved_start(&clone, &branch, &floors)?,
            false => None,
        };
        let over = saved.as_ref().and_then(|(_, files)| files.clone());
        // Files go over a worktree that is moved into place only once they
        // are, so a crash never leaves the real path half restored.
        let dir = if over.is_some() { &staging } else { &path };
        let mut add: Vec<&OsStr> = vec!["worktree".as_ref(), "add".as_ref()];
        let start;
        if had_local {
            // The branch survived a crash, or was made from the remote one:
            // check it out as it is, keeping its commits, and move it on to
            // the saved head when that is ahead.
            if let Some((commit, _)) = &saved {
                self.git(&clone, &["branch", "--force", &branch, commit])?;
            }
            add.extend([dir.as_os_str(), branch.as_ref()]);
        } else {
            start = match (saved, pushed) {
                (Some((commit, _)), _) => commit,
                (None, Some(pushed)) => pushed,
                (None, None) => format!("refs/remotes/{REMOTE}/{}", self.main),
            };
            add.extend([
                "--no-track".as_ref(),
                "-b".as_ref(),
                branch.as_ref(),
                dir.as_os_str(),
                start.as_ref(),
            ]);
        }
        self.git(&clone, &add)?;
        if let Some(files) = over {
            self.lay_over(&clone, dir, &path, &files)?;
        }
        // The lock is held: set the clone's extension here, the rest in the worktree.
        self.git(&clone, &["config", "extensions.worktreeConfig", "true"])?;
        self.set_worktree_credentials(&path)?;
        Ok(Worktree { path, branch })
    }

    /// Where a fresh worktree of `branch` starts when the remote holds work
    /// saved after a job ([`wip_ref`]), fetched by name since a clone does
    /// not bring it: the commit to check out, and the saved commit whose
    /// files go over it when it saved uncommitted work. `None` when nothing
    /// is saved, or the saved head does not descend from every one of
    /// `floors`, the heads the worktree would start from otherwise (the
    /// local branch, and the branch on the remote that it pushes to): ancestry
    /// decides, not dates.
    fn saved_start(
        &self,
        clone: &Path,
        branch: &str,
        floors: &[String],
    ) -> Result<Option<(String, Option<String>)>, PortError> {
        let saved = wip_ref(branch);
        if self.git(clone, &["ls-remote", REMOTE, &saved])?.is_empty() {
            return Ok(None);
        }
        let refspec = format!("+{saved}:{saved}");
        self.git(clone, &["fetch", "--quiet", REMOTE, &refspec])?;
        let commit = self.git(clone, &["rev-parse", &format!("{saved}^{{commit}}")])?;
        for floor in floors {
            if !self.contains(clone, floor, &commit)? {
                return Ok(None);
            }
        }
        Ok(Some(match self.is_save(clone, &commit)? {
            true => (format!("{commit}^"), Some(commit)),
            false => (commit, None),
        }))
    }

    /// Whether `commit` is a save of uncommitted work, not an ordinary commit
    /// that shares its subject: the trailer `save_wip` writes and a single
    /// parent too.
    fn is_save(&self, clone: &Path, commit: &str) -> Result<bool, PortError> {
        let message = self.git(clone, &["log", "-1", "--format=%B", commit])?;
        let parents = self.git(clone, &["log", "-1", "--format=%P", commit])?;
        Ok(message.lines().next() == Some(WIP_SUBJECT)
            && message.lines().any(|line| line == WIP_TRAILER)
            && parents.split_whitespace().count() == 1)
    }

    /// Removes a restore a crash cut short at `staging` ([`restoring`]): its
    /// files are only half laid, and the saved work is read again.
    fn clear_staging(&self, clone: &Path, staging: &Path) -> Result<(), PortError> {
        if staging.exists() {
            let args: [&OsStr; 5] = [
                "worktree".as_ref(),
                "remove".as_ref(),
                "--force".as_ref(),
                "--force".as_ref(),
                staging.as_os_str(),
            ];
            let _ = self.run(clone, &args)?;
            if staging.exists() {
                fs::remove_dir_all(staging).map_err(|error| {
                    failed(format!("cannot remove {}: {error}", staging.display()))
                })?;
            }
            self.git(clone, &["worktree", "prune"])?;
        }
        Ok(())
    }

    /// Where the worktree at `path` keeps the save a reroot left out
    /// ([`KEPT_SAVE`]).
    fn kept_save(&self, path: &Path) -> Result<PathBuf, PortError> {
        let dir = self.git(path, &["rev-parse", "--absolute-git-dir"])?;
        Ok(PathBuf::from(dir).join(KEPT_SAVE))
    }

    /// The save the worktree at `path` keeps aside for its next job, with the
    /// file that holds it. A file that cannot be read is an error, never "no
    /// save": the job would start without the work and a later save would
    /// replace the ref that still holds it.
    fn pending_save(&self, path: &Path) -> Result<Option<(PathBuf, String)>, PortError> {
        let kept = self.kept_save(path)?;
        match fs::read_to_string(&kept) {
            Ok(save) => Ok(Some((kept, save.trim().to_string()))),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(failed(format!("{}: {error}", kept.display()))),
        }
    }

    /// The blob `spec` names, or none when it names nothing.
    fn blob_named(&self, dir: &Path, spec: &str) -> Result<Option<String>, PortError> {
        let output = self.run(dir, &["rev-parse", "--verify", "--quiet", spec])?;
        Ok(output.success.then(|| output.stdout.trim().to_string()))
    }

    /// The tree of the change `save` made to its parent, merged onto the
    /// commit `onto`. A conflict in a text file is written with its markers.
    /// Git cannot mark a binary file or the like: the tree keeps `onto`'s
    /// bytes there, and the save's come beside them as `<path>.yard-saved`,
    /// so that no saved work is dropped without a trace.
    fn merge_save(&self, dir: &Path, onto: &str, save: &str) -> Result<String, PortError> {
        let base = format!("--merge-base={save}^");
        let args = [
            "merge-tree",
            "--write-tree",
            "--name-only",
            "-z",
            &base,
            onto,
            save,
        ];
        let output = self.run(dir, &args)?;
        // Exit 1 is a conflict: the tree is written all the same.
        if !matches!(output.code, Some(0 | 1)) {
            return Err(output.failure(&args));
        }
        // `tree NUL`, then with a conflict its paths, each ended by a NUL, and
        // an empty entry before the messages.
        let mut fields = output.stdout.split('\0');
        let tree = fields.next().unwrap_or_default().to_string();
        let mut beside = Vec::new();
        for path in fields.take_while(|path| !path.is_empty()) {
            let (Some(merged), Some(saved)) = (
                self.blob_named(dir, &format!("{tree}:{path}"))?,
                self.blob_named(dir, &format!("{save}:{path}"))?,
            ) else {
                continue;
            };
            let text = self.git(dir, &["cat-file", "blob", &merged])?;
            if merged != saved && !text.lines().any(|line| line.starts_with("<<<<<<< ")) {
                beside.push((format!("{path}.yard-saved"), saved));
            }
        }
        if beside.is_empty() {
            return Ok(tree);
        }
        let git_dir = PathBuf::from(self.git(dir, &["rev-parse", "--absolute-git-dir"])?);
        let index = git_dir.join("yard-merge-index");
        let _ = fs::remove_file(&index);
        let env = [("GIT_INDEX_FILE", index.as_os_str())];
        let made = self
            .git_env(dir, &["read-tree", &tree], &env)
            .and_then(|_| {
                for (path, blob) in &beside {
                    let entry = format!("100644,{blob},{path}");
                    self.git_env(dir, &["update-index", "--add", "--cacheinfo", &entry], &env)?;
                }
                self.git_env(dir, &["write-tree"], &env)
            });
        let _ = fs::remove_file(&index);
        made
    }

    /// Lays the files saved in `files` over the worktree at `dir` as
    /// uncommitted changes, then moves it to `path`: the worktree takes the
    /// saved tree, and the index goes back to the head.
    fn lay_over(
        &self,
        clone: &Path,
        dir: &Path,
        path: &Path,
        files: &str,
    ) -> Result<(), PortError> {
        self.git(dir, &["read-tree", "-m", "-u", "HEAD", files])?;
        self.git(dir, &["reset", "--quiet"])?;
        self.move_into_place(clone, dir, path)
    }

    /// Moves the worktree at `dir` to `path`.
    fn move_into_place(&self, clone: &Path, dir: &Path, path: &Path) -> Result<(), PortError> {
        let args: [&OsStr; 4] = [
            "worktree".as_ref(),
            "move".as_ref(),
            dir.as_os_str(),
            path.as_os_str(),
        ];
        self.git(clone, &args)?;
        Ok(())
    }

    /// The remote branch the local branch `local` pushes to: the one it
    /// tracks (see [`Git::worktree_on`]), else its own name.
    fn upstream(&self, dir: &Path, local: &str) -> Result<String, PortError> {
        Ok(self
            .tracked(dir, local)?
            .unwrap_or_else(|| local.to_string()))
    }

    /// The remote branch the local branch `local` tracks, if any.
    fn tracked(&self, dir: &Path, local: &str) -> Result<Option<String>, PortError> {
        let key = format!("branch.{local}.merge");
        let read = self.run(dir, &["config", "--get", &key])?;
        if !read.success {
            return Ok(None);
        }
        let merge = read.stdout.trim();
        Ok(Some(
            merge
                .strip_prefix("refs/heads/")
                .unwrap_or(merge)
                .to_string(),
        ))
    }

    /// [`Git::workflow_files`] with `head` as the commit to be pushed: the
    /// worktree's head, or the commit a close would save.
    fn workflow_files_at(
        &self,
        worktree: &Worktree,
        head: &CommitSha,
        against: Option<&str>,
    ) -> Result<WorkflowFiles, PortError> {
        let path = &worktree.path;
        let remote = {
            // The fetch writes the shared `origin/<branch>` ref: queue behind other lanes.
            let _clone = self.lock_clone_of(worktree)?;
            // Main as it is now: a head that merged a main this clone has not
            // fetched (a lane moved from another host, a merge made by hand)
            // would otherwise be measured against an older base, and the
            // workflow lines the merge brought would read as the branch's.
            self.git(path, &["fetch", "--quiet", REMOTE, &self.main])?;
            match against {
                // A ref the save will update: read what it holds.
                Some(reference) => match self
                    .git(path, &["ls-remote", REMOTE, reference])?
                    .is_empty()
                {
                    true => None,
                    false => {
                        self.git(path, &["fetch", "--quiet", REMOTE, reference])?;
                        Some(self.git(path, &["rev-parse", "FETCH_HEAD^{commit}"])?)
                    }
                },
                None => {
                    let target = self.upstream(path, &worktree.branch)?;
                    let heads = format!("refs/heads/{target}");
                    match self
                        .git(path, &["ls-remote", "--heads", REMOTE, &heads])?
                        .is_empty()
                    {
                        true => None,
                        false => {
                            self.git(path, &["fetch", "--quiet", REMOTE, &target])?;
                            let seen = format!("refs/remotes/{REMOTE}/{target}");
                            Some(self.git(path, &["rev-parse", &seen])?)
                        }
                    }
                }
            }
        };
        // The newest commit of main the head descends from, as just fetched:
        // the base of `git diff <main>...<head>`. None when they share no
        // history.
        let main = format!("refs/remotes/{REMOTE}/{}", self.main);
        let base = self.run(path, &["merge-base", head.0.as_str(), main.as_str()])?;
        let base = base.success.then(|| base.stdout.trim().to_string());
        let blobs = |commit: &Option<String>| match commit {
            Some(commit) => self.workflow_blobs(path, commit),
            None => Ok(Default::default()),
        };
        let sides = [
            blobs(&Some(head.0.clone()))?,
            blobs(&remote)?,
            blobs(&base)?,
        ];
        let mut paths: Vec<&String> = sides.iter().flat_map(|side| side.keys()).collect();
        paths.sort();
        paths.dedup();
        let text = |side: usize, file: &str| {
            sides[side]
                .get(file)
                .map(|object| self.blob(path, object))
                .transpose()
        };
        let files = paths
            .into_iter()
            .map(|file| {
                Ok(WorkflowFile {
                    path: file.clone(),
                    head: text(0, file)?,
                    remote: text(1, file)?,
                    base: text(2, file)?,
                })
            })
            .collect::<Result<_, PortError>>()?;
        Ok(WorkflowFiles {
            remote: remote.map(CommitSha),
            files,
        })
    }

    /// Each file under `.github/workflows/` at `commit`, by path, with its
    /// blob id.
    fn workflow_blobs(
        &self,
        dir: &Path,
        commit: &str,
    ) -> Result<std::collections::BTreeMap<String, String>, PortError> {
        let args = ["ls-tree", "-r", "-z", commit, "--", ".github/workflows/"];
        let output = self.run(dir, &args)?;
        if !output.success {
            return Err(output.failure(&args));
        }
        // `<mode> <type> <object>\t<path>`, NUL-terminated.
        Ok(output
            .stdout
            .split('\0')
            .filter_map(|entry| {
                let (meta, path) = entry.split_once('\t')?;
                let mut meta = meta.split(' ');
                let (_, kind, object) = (meta.next()?, meta.next()?, meta.next()?);
                (kind == "blob").then(|| (path.to_string(), object.to_string()))
            })
            .collect())
    }

    /// The text of file `path` at `rev`, or `None` when the tree lacks it
    /// or it is a directory or a symlink. `ls-tree` succeeds with no output
    /// for a path the tree lacks and fails for a rev it cannot read: an
    /// unreadable rev is an error, not a missing file.
    fn file_at(
        &self,
        worktree: &Worktree,
        rev: &str,
        path: &str,
    ) -> Result<Option<String>, PortError> {
        let path = git_path(path);
        if path.is_empty() {
            return Ok(None);
        }
        let listed = self.git(&worktree.path, &["ls-tree", "-z", rev, "--", path.as_str()])?;
        let object = listed.split('\0').find_map(|entry| {
            let (meta, name) = entry.split_once('\t')?;
            let mut meta = meta.split(' ');
            let (mode, kind, object) = (meta.next()?, meta.next()?, meta.next()?);
            (name == path && matches!(mode, "100644" | "100755") && kind == "blob")
                .then(|| object.to_string())
        });
        object
            .map(|object| self.blob(&worktree.path, &object))
            .transpose()
    }

    /// The text of blob `object`, as stored.
    fn blob(&self, dir: &Path, object: &str) -> Result<String, PortError> {
        let args = ["cat-file", "blob", object];
        let output = self.run(dir, &args)?;
        match output.success {
            true => Ok(output.stdout),
            false => Err(output.failure(&args)),
        }
    }

    /// Where a re-rooted worktree starts, of the branch's head and the head
    /// saved under its wip ref: the saved head when it descends from the
    /// branch's, else the branch's. Ancestry decides, not dates (parks.md
    /// section 3).
    fn saved_or_branch(&self, dir: &Path, branch: &str, saved: &str) -> Result<String, PortError> {
        Ok(match self.contains(dir, branch, saved)? {
            true => saved.to_string(),
            false => branch.to_string(),
        })
    }

    /// Whether `reference` names a commit in the repo at `dir`.
    fn exists(&self, dir: &Path, reference: &str) -> Result<bool, PortError> {
        let commit = format!("{reference}^{{commit}}");
        Ok(self
            .run(dir, &["rev-parse", "--verify", "--quiet", &commit])?
            .success)
    }
}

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

fn read_all(mut file: File) -> String {
    let mut bytes = Vec::new();
    let _ = file.seek(SeekFrom::Start(0));
    let _ = file.read_to_end(&mut bytes);
    String::from_utf8_lossy(&bytes).into_owned()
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
fn repo_path(repo: &str) -> Result<PathBuf, PortError> {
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
    pub fn check_clone(&self, repo: &str) -> Result<(), PortError> {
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

/// The git config key of the credential helper for GitHub.
const CREDENTIAL_HELPER: &str = "credential.https://github.com.helper";
/// Makes git send the repo path to the helper.
const USE_HTTP_PATH: &str = "credential.https://github.com.useHttpPath";

/// The changes `diff -U0` shows: each line removed, with its number on the
/// old side, and each added, with its number on the new side.
#[derive(Default)]
struct LineChanges {
    removed: Vec<(usize, String)>,
    added: Vec<(usize, String)>,
}

fn line_changes(diff: &str) -> LineChanges {
    let mut changes = LineChanges::default();
    let (mut old, mut new) = (0, 0);
    let mut in_hunk = false;
    for line in diff.lines() {
        if let Some(header) = line.strip_prefix("@@ -") {
            // `@@ -old[,count] +new[,count] @@`
            let mut fields = header.split(' ');
            let start = |field: Option<&str>| -> usize {
                field
                    .and_then(|field| field.trim_start_matches('+').split(',').next())
                    .and_then(|number| number.parse().ok())
                    .unwrap_or(0)
            };
            old = start(fields.next());
            new = start(fields.next());
            in_hunk = true;
        } else if !in_hunk {
            continue;
        } else if let Some(text) = line.strip_prefix('-') {
            changes.removed.push((old, text.to_string()));
            old += 1;
        } else if let Some(text) = line.strip_prefix('+') {
            changes.added.push((new, text.to_string()));
            new += 1;
        }
    }
    changes
}

/// A conflict-marker line of `kind` (one of `<`, `=`, `>`), as git writes it
/// with `merge.conflictStyle=merge`, which yard pins for every merge and
/// remerge diff it runs: `<` and `>` are seven of the character, a space and
/// a non-empty label, which git always writes; `=` is seven and nothing
/// else. A bare `<<<<<<<` is the file's own. There is no `|` base marker: a
/// `|||||||` line is the file's own content too.
fn marker(line: &str, kind: char) -> bool {
    let rest = line.trim_start_matches(kind);
    if line.len() - rest.len() != 7 {
        return false;
    }
    match kind {
        '=' => rest.is_empty(),
        _ => rest
            .strip_prefix(' ')
            .is_some_and(|label| !label.is_empty()),
    }
}

/// Where a removed line of a conflicted file stands among the conflict
/// regions git's own merge left in it: the markers are the removed lines
/// from `<<<<<<<` to `>>>>>>>`; a line that looks like one outside a region
/// is the file's own. A region has one separator: the first removed line of
/// exactly seven `=` in it. Later ones are the file's own text (a Markdown
/// rule), whichever side wrote them, and are counted.
#[derive(Default)]
struct Markers {
    inside: bool,
    separated: bool,
}

impl Markers {
    /// Whether the removed `line` is a conflict marker.
    fn removed(&mut self, line: &str) -> bool {
        match self.inside {
            false if marker(line, '<') => {
                self.inside = true;
                self.separated = false;
                true
            }
            true if marker(line, '>') => {
                self.inside = false;
                true
            }
            true if marker(line, '=') && !self.separated => {
                self.separated = true;
                true
            }
            _ => false,
        }
    }
}

/// The path of a `diff --git` header's `names` (what follows the keyword):
/// git quotes a path with non-ASCII characters, tabs, newlines, quotes or
/// backslashes in C style, each half separately. With no rename both halves
/// are the path.
fn header_path(names: &str) -> Option<String> {
    if let Some(quoted) = names.strip_prefix('"') {
        let (path, _) = unquote(quoted)?;
        return Some(path.strip_prefix("a/")?.to_string());
    }
    let names = names.strip_prefix("a/")?;
    names
        .get(..names.len().saturating_sub(3) / 2)
        .map(str::to_string)
}

/// The text of a C-style quoted string whose opening quote is already
/// consumed, and what follows its closing quote.
fn unquote(text: &str) -> Option<(String, &str)> {
    let mut bytes = Vec::new();
    let raw = text.as_bytes();
    let mut at = 0;
    while let Some(&byte) = raw.get(at) {
        at += 1;
        match byte {
            b'"' => {
                let path = String::from_utf8_lossy(&bytes).into_owned();
                return Some((path, text.get(at..)?));
            }
            b'\\' => {
                let escaped = *raw.get(at)?;
                at += 1;
                bytes.push(match escaped {
                    b'a' => 7,
                    b'b' => 8,
                    b'f' => 12,
                    b'n' => b'\n',
                    b'r' => b'\r',
                    b't' => b'\t',
                    b'v' => 11,
                    b'0'..=b'3' => {
                        let digits = raw.get(at..at + 2)?;
                        at += 2;
                        let octal = [escaped, digits[0], digits[1]];
                        u8::from_str_radix(std::str::from_utf8(&octal).ok()?, 8).ok()?
                    }
                    other => other,
                });
            }
            other => bytes.push(other),
        }
    }
    None
}

impl LiveGit {
    /// The files `git show --remerge-diff` shows for `commit`, with the lines
    /// it adds and removes against git's own merge, markers left out.
    fn remerged(
        &self,
        worktree: &Worktree,
        commit: &CommitSha,
    ) -> Result<Vec<Remerged>, PortError> {
        // The conflict style the user set is no business of the measure: the
        // `diff3` base section is not a line the resolution dropped.
        let args = [
            "-c",
            "merge.conflictStyle=merge",
            "show",
            "--remerge-diff",
            "--format=",
            "--no-color",
            "--no-ext-diff",
            "--no-renames",
            commit.0.as_str(),
        ];
        let shown = self.git(&worktree.path, &args)?;
        let mut files: Vec<Remerged> = Vec::new();
        let mut markers = Markers::default();
        let mut in_hunk = false;
        for line in shown.lines() {
            if let Some(names) = line.strip_prefix("diff --git ") {
                files.push(Remerged {
                    path: header_path(names).unwrap_or_else(|| names.to_string()),
                    ..Remerged::default()
                });
                markers = Markers::default();
                in_hunk = false;
                continue;
            }
            let Some(file) = files.last_mut() else {
                continue;
            };
            if !in_hunk {
                if line.starts_with("remerge CONFLICT") {
                    file.conflicted = true;
                }
                in_hunk = line.starts_with("@@ ");
            } else if line.starts_with("@@ ") {
                // A later hunk of the file: its markers are the same regions.
            } else if line.starts_with('+') {
                file.added += 1;
            } else if let Some(text) = line.strip_prefix('-') {
                let is_marker = file.conflicted && markers.removed(text);
                file.removed += u32::from(!is_marker);
            }
        }
        Ok(files)
    }

    /// Whether `file` is binary on either side of the merge of `ours` and
    /// `theirs`: `git diff --numstat` counts no lines in it.
    fn binary(
        &self,
        worktree: &Worktree,
        ours: &CommitSha,
        theirs: &CommitSha,
        file: &str,
    ) -> Result<bool, PortError> {
        let spec = format!(":(literal){file}");
        let args = [
            "diff",
            "--numstat",
            "--no-renames",
            &ours.0,
            &theirs.0,
            "--",
            &spec,
        ];
        let numstat = self.git(&worktree.path, &args)?;
        Ok(numstat.lines().any(|line| line.starts_with("-\t-\t")))
    }

    /// `git diff -U0` of `file` from `from` to `to`.
    fn changes(
        &self,
        worktree: &Worktree,
        from: &str,
        to: &str,
        file: &str,
    ) -> Result<LineChanges, PortError> {
        let spec = format!(":(literal){file}");
        let args = [
            "diff",
            "-U0",
            "--no-color",
            "--no-ext-diff",
            "--no-renames",
            from,
            to,
            "--",
            &spec,
        ];
        Ok(line_changes(&self.git(&worktree.path, &args)?))
    }

    /// Each change of either side to `file` that the merge `commit` undid,
    /// from the file's versions at the merge base, each parent and the
    /// merge: a line a side added that the merge lacks is dropped; a line a
    /// side deleted that the merge holds is restored. A change of main's
    /// (`theirs`) is named by the subject of the main commit that made it.
    fn undone(
        &self,
        worktree: &Worktree,
        commit: &CommitSha,
        ours: &CommitSha,
        theirs: &CommitSha,
        file: &str,
    ) -> Result<Vec<Undone>, PortError> {
        let path = &worktree.path;
        let base = self.git(path, &["merge-base", &ours.0, &theirs.0])?;
        let merged = self.changes(worktree, &base, &commit.0, file)?;
        let deleted: Vec<usize> = merged.removed.iter().map(|(at, _)| *at).collect();
        let mut undone = Vec::new();
        for (side, main) in [(ours, false), (theirs, true)] {
            let made = self.changes(worktree, &base, &side.0, file)?;
            let lost = self.changes(worktree, &side.0, &commit.0, file)?;
            let lost: Vec<usize> = lost.removed.iter().map(|(at, _)| *at).collect();
            let range = format!("{base}..{}", side.0);
            for (at, line) in &made.added {
                if !lost.contains(at) {
                    continue;
                }
                let main = match main {
                    true => Some(self.blamed(worktree, &range, *at, file)?),
                    false => None,
                };
                undone.push(Undone {
                    file: file.to_string(),
                    restored: false,
                    main,
                    line: line.clone(),
                });
            }
            for (at, line) in &made.removed {
                if deleted.contains(at) {
                    continue;
                }
                let main = match main {
                    true => Some(self.deleted_by(worktree, &base, &side.0, *at, file)?),
                    false => None,
                };
                undone.push(Undone {
                    file: file.to_string(),
                    restored: true,
                    main,
                    line: line.clone(),
                });
            }
        }
        Ok(undone)
    }

    /// The subject of the commit in `range` that wrote line `at` of `file`.
    fn blamed(
        &self,
        worktree: &Worktree,
        range: &str,
        at: usize,
        file: &str,
    ) -> Result<String, PortError> {
        let lines = format!("{at},{at}");
        let args = ["blame", "--porcelain", "-L", &lines, range, "--", file];
        let blame = self.git(&worktree.path, &args)?;
        Ok(blame
            .lines()
            .find_map(|line| line.strip_prefix("summary "))
            .unwrap_or("a commit on main")
            .to_string())
    }

    /// The subject of the commit between `base` and `side` that deleted line
    /// `at` of `file`'s version at `base`: the first commit after the last
    /// one that still held that line, found by a reverse blame.
    fn deleted_by(
        &self,
        worktree: &Worktree,
        base: &str,
        side: &str,
        at: usize,
        file: &str,
    ) -> Result<String, PortError> {
        let fallback = "a commit on main".to_string();
        let (path, range, lines) = (
            &worktree.path,
            format!("{base}..{side}"),
            format!("{at},{at}"),
        );
        let args = [
            "blame",
            "--reverse",
            "--porcelain",
            "-L",
            &lines,
            &range,
            "--",
            file,
        ];
        let blame = self.git(path, &args)?;
        let Some(last) = blame.split_whitespace().next() else {
            return Ok(fallback);
        };
        let after = format!("{last}..{side}");
        let args = [
            "rev-list",
            "--reverse",
            "--topo-order",
            "--ancestry-path",
            &after,
        ];
        let walked = self.git(path, &args)?;
        let Some(first) = walked.lines().next() else {
            return Ok(fallback);
        };
        let subject = self.git(path, &["show", "--no-patch", "--format=%s", first])?;
        Ok(subject.lines().next().map_or(fallback, str::to_string))
    }
}

impl Git for LiveGit {
    fn park_bundle(
        &self,
        repo: &str,
        ticket: TicketId,
        outgoing: bundle::Outgoing,
    ) -> Result<Option<bundle::Bundled>, PortError> {
        self.bundle_with(repo, ticket, outgoing, true)
    }

    fn worktree(&self, repo: &str, ticket: TicketId) -> Result<Worktree, PortError> {
        self.make_worktree(repo, ticket, true)
    }

    fn fresh_worktree(&self, repo: &str, ticket: TicketId) -> Result<Worktree, PortError> {
        self.make_worktree(repo, ticket, false)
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
            return Ok(Located::Here);
        }
        let located = self.located(&relative, ticket);
        if usable(&located.path)? {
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
            Start::Wip => {
                let saved = fetch(&wip, wip.clone())?;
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
        if *start != Start::Wip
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
        // A merge in progress (a repair job's) keeps the index its job
        // resolves: laying files over it would refuse, or lose the
        // resolution. The save stays kept for the next job after the merge
        // is committed.
        if self
            .run(path, &["rev-parse", "--verify", "--quiet", "MERGE_HEAD"])?
            .success
        {
            return Ok(None);
        }
        // The save's change against its parent, merged onto the head as it is
        // now.
        let tree = self.merge_save(path, "HEAD", &save)?;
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

    fn current_head(&self, worktree: &Worktree) -> Result<CommitSha, PortError> {
        self.head(&worktree.path)
    }

    fn save_wip(&self, worktree: &Worktree) -> Result<CommitSha, PortError> {
        let commit = self.wip_commit(worktree)?;
        let _clone = self.lock_clone_of(worktree)?;
        // Forced: a save of uncommitted work is replaced by the next one.
        let refspec = format!("+{}:{}", commit.0, wip_ref(&worktree.branch));
        self.git(&worktree.path, &["push", "--quiet", REMOTE, &refspec])?;
        Ok(commit)
    }

    fn push(&self, worktree: &Worktree) -> Result<CommitSha, PortError> {
        let head = self.head(&worktree.path)?;
        self.push_commit(worktree, &head)?;
        Ok(head)
    }

    fn merge_main(&self, worktree: &Worktree) -> Result<MergeMain, PortError> {
        let path = &worktree.path;
        {
            let _clone = self.lock_clone_of(worktree)?;
            self.git(path, &["fetch", "--quiet", REMOTE, &self.main])?;
        }
        let before = self.head(path)?;
        let main = format!("refs/remotes/{REMOTE}/{}", self.main);
        // The style is pinned: a `diff3` base section would write `|||||||`
        // lines the repair's measure does not know.
        let args = [
            "-c",
            "merge.conflictStyle=merge",
            "merge",
            "--no-edit",
            main.as_str(),
        ];
        let merge = self.run(path, &args)?;
        if !merge.success {
            // `-z`: paths as stored, with no quoting of non-ASCII names, and
            // not trimmed.
            let args = ["diff", "--name-only", "--diff-filter=U", "-z"];
            let conflicted = self.run(path, &args)?;
            if !conflicted.success {
                return Err(conflicted.failure(&args));
            }
            let paths: Vec<String> = conflicted
                .stdout
                .split('\0')
                .filter(|path| !path.is_empty())
                .map(str::to_string)
                .collect();
            if paths.is_empty() {
                return Err(merge.failure(&args));
            }
            let main = CommitSha(self.git(path, &["rev-parse", "MERGE_HEAD"])?);
            return Ok(MergeMain::Conflict { main, paths });
        }
        let after = self.head(path)?;
        Ok(if after == before {
            MergeMain::UpToDate
        } else {
            MergeMain::Merged(after)
        })
    }

    fn renumber_migrations(
        &self,
        worktree: &Worktree,
        rule: &Migrations,
        merge: &CommitSha,
    ) -> Result<Option<Renumbered>, PortError> {
        let path = &worktree.path;
        let head = self.head(path)?;
        let parents = self.parents(worktree, merge)?;
        let [_, main] = &parents[..] else {
            return Ok(None);
        };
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
        let renames = match migrations::plan(&entries(main)?, &entries(&head)?, rule.version) {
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
        let apply = || -> Result<(), PortError> {
            for (file, text, _) in &rewrites {
                fs::write(path.join(file), text)
                    .map_err(|error| failed(format!("write {file}: {error}")))?;
                self.git(path, &["add", "--", file])?;
            }
            for (from, to) in &renames {
                let (from, to) = (format!("{dir}/{from}"), format!("{dir}/{to}"));
                self.git(path, &["mv", "--", &from, &to])?;
            }
            match &head == merge {
                true => self.git(path, &["commit", "--quiet", "--amend", "--no-edit"])?,
                false => self.git(path, &["commit", "--quiet", "-m", RENUMBER_MESSAGE])?,
            };
            Ok(())
        };
        if let Err(error) = apply() {
            // The worktree was clean: put the merge back as git made it, so
            // the clash takes today's path and a retry sees no half-made
            // renumber.
            let _ = self.run(path, &["reset", "--quiet", "--hard", head.0.as_str()]);
            return Err(error);
        }
        Ok(Some(Renumbered {
            commit: self.head(path)?,
            renumbers,
        }))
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

    fn stray_paths(&self, worktree: &Worktree) -> Result<Vec<String>, PortError> {
        self.stray_paths_in(worktree)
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
        let diff = self.git(
            path,
            &[
                "diff",
                "--no-renames",
                "--no-ext-diff",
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

    fn pushed_paths(&self, worktree: &Worktree, source: &str) -> Result<Vec<String>, PortError> {
        if source.starts_with('-') {
            return Err(PortError::Failed {
                port: "git",
                message: format!("`{source}` is not a commit"),
            });
        }
        let commit = format!("{source}^{{commit}}");
        let head = self.git(
            &worktree.path,
            &["rev-parse", "--verify", "--end-of-options", commit.as_str()],
        )?;
        let range = format!("refs/remotes/{REMOTE}/{}..{head}", self.main);
        // `-m`: a merge is shown against each parent, so what an evil merge
        // changed is seen. Each commit on its own: an edit a later commit
        // reverts is in the push, though not in the net diff.
        let args = [
            "log",
            "-m",
            "--no-renames",
            "--name-only",
            "--format=",
            "-z",
            range.as_str(),
        ];
        let output = self.run(&worktree.path, &args)?;
        if !output.success {
            return Err(output.failure(&args));
        }
        let mut paths: Vec<String> = Vec::new();
        for path in output.stdout.split('\0').filter(|path| !path.is_empty()) {
            if !paths.iter().any(|seen| seen == path) {
                paths.push(path.to_string());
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
            let target = self.upstream(path, &worktree.branch)?;
            self.git(path, &["fetch", "--quiet", REMOTE, &target])?;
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
        Ok(worktree)
    }

    fn clear_build(
        &self,
        repo: &str,
        ticket: TicketId,
        paths: Option<&[String]>,
    ) -> Result<Vec<super::ClearedPath>, PortError> {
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
        // `--delete` fails on a ref the remote does not have, so look first.
        let reference = format!("refs/heads/{branch}");
        let listed = self.git(&clone, &["ls-remote", "--heads", REMOTE, &reference])?;
        if !listed.is_empty()
            && let Err(error) = self.git(&clone, &["push", "--quiet", REMOTE, "--delete", &branch])
        {
            // Another actor may delete the branch after the look above. The
            // push is then refused for a ref the remote no longer has: gone is
            // what was asked, so only a ref still there is a failure.
            if !self
                .git(&clone, &["ls-remote", "--heads", REMOTE, &reference])?
                .is_empty()
            {
                return Err(error);
            }
        }
        // The work saved after each job goes with the branch. It is named
        // for the ticket's own branch, as `save_wip` names it, not for the
        // imported one deleted above.
        let saved = wip_ref(&local);
        if !self.git(&clone, &["ls-remote", REMOTE, &saved])?.is_empty()
            && let Err(error) = self.git(&clone, &["push", "--quiet", REMOTE, "--delete", &saved])
            && !self.git(&clone, &["ls-remote", REMOTE, &saved])?.is_empty()
        {
            return Err(error);
        }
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
        let commit = self.closed_commit(&worktree, ticket)?;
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
    ) -> Result<Option<super::ClosedWorkflows>, PortError> {
        let worktree = self.located(&repo_path(repo)?, ticket);
        if !worktree.path.exists() {
            return Ok(None);
        }
        let commit = self.closed_commit(&worktree, ticket)?;
        let reference = closed_ref(ticket);
        let files = self
            .workflow_files_at(&worktree, &commit, Some(&reference))?
            .files;
        Ok(Some(super::ClosedWorkflows { commit, files }))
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
        let reference = closed_ref(ticket);
        let listed = |git: &LiveGit| git.git(&clone, &["ls-remote", REMOTE, &reference]);
        if !listed(self)?.is_empty()
            && let Err(error) =
                self.git(&clone, &["push", "--quiet", REMOTE, "--delete", &reference])
            && !listed(self)?.is_empty()
        {
            return Err(error);
        }
        Ok(())
    }

    fn push_saved(
        &self,
        repo: &str,
        ticket: TicketId,
        saved: &CommitSha,
        branch: &str,
    ) -> Result<bool, PortError> {
        let relative = repo_path(repo)?;
        let clone = self.clones.join(&relative);
        let _clone = self.lock_clone(&relative)?;
        let wip = wip_ref(&self.located(&relative, ticket).branch);
        // A clone does not bring the wip ref: fetch it by name.
        self.git(
            &clone,
            &["fetch", "--quiet", REMOTE, &format!("+{wip}:{wip}")],
        )?;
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
            let saved_commit =
                self.git(&clone, &["rev-parse", &format!("{}^{{commit}}", saved.0)])?;
            if tip == saved_commit {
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
        }
        // No `+`: a branch that moved on another path refuses the push.
        let refspec = format!("{}:{reference}", saved.0);
        self.git(&clone, &["push", "--quiet", REMOTE, &refspec])?;
        Ok(true)
    }
}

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
mod tests {
    use std::collections::HashMap;
    use std::ffi::OsString;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use super::header_path;
    use super::{GLOBAL_CONFIG, LiveGit, NOTHING_TO_COMMIT};
    use crate::ports::PortError;
    use crate::ports::git::{
        Git, Located, MergeMain, Migrations, RENUMBER_MESSAGE, Remerged, Renumber, Resolution,
        Start, Undone, VersionFormat, Worktree,
    };
    use crate::types::{CommitSha, TicketId};

    const REPO: &str = "example/widgets";
    const TICKET: TicketId = TicketId(7);

    /// A bare remote with one commit on `main`, a clone of it, and an adapter
    /// over both, all in a fresh temporary directory removed on drop.
    struct Sandbox {
        root: PathBuf,
        git: LiveGit,
    }

    impl Sandbox {
        fn new() -> Sandbox {
            let root = crate::testing::temp_path("live-git");
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(&root).unwrap();
            let sandbox = Sandbox {
                git: LiveGit::new(root.join("clones"), root.join("worktrees")),
                root,
            };
            sandbox.run(
                &sandbox.root,
                &["init", "--quiet", "--bare", "-b", "main", "remote.git"],
            );
            let seed = sandbox.checkout("seed");
            sandbox.write(&seed, "README", "widgets\n");
            sandbox.run(&seed, &["add", "README"]);
            sandbox.run(&seed, &["commit", "--quiet", "-m", "first"]);
            sandbox.run(&seed, &["push", "--quiet", "origin", "main"]);
            let clone = sandbox.git.clones.join(REPO);
            fs::create_dir_all(clone.parent().unwrap()).unwrap();
            sandbox.clone_to(&clone);
            sandbox
        }

        fn run(&self, dir: &Path, args: &[&str]) -> String {
            self.git.git(dir, args).unwrap()
        }

        fn clone_to(&self, dir: &Path) {
            let remote = self.root.join("remote.git");
            let args = [
                "clone".as_ref(),
                "--quiet".as_ref(),
                remote.as_os_str(),
                dir.as_os_str(),
            ];
            self.git.git(&self.root, &args).unwrap();
            // Identity and signing are set in the clone so no user config matters.
            self.run(dir, &["config", "user.name", "yard test"]);
            self.run(dir, &["config", "user.email", "yard-test@example.invalid"]);
            self.run(dir, &["config", "commit.gpgsign", "false"]);
        }

        /// A second clone, standing in for someone else pushing to the remote.
        fn checkout(&self, name: &str) -> PathBuf {
            let dir = self.root.join(name);
            self.clone_to(&dir);
            dir
        }

        fn write(&self, dir: &Path, file: &str, text: &str) {
            let path = dir.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }

        /// Commit `file` with `text` on `main` in a fresh clone and push it.
        fn push_to_main(&self, name: &str, file: &str, text: &str) {
            let other = self.checkout(name);
            self.write(&other, file, text);
            self.run(&other, &["add", file]);
            self.run(&other, &["commit", "--quiet", "-m", "main moves"]);
            self.run(&other, &["push", "--quiet", "origin", "main"]);
        }

        fn remote_head(&self, branch: &str) -> String {
            self.run(&self.root.join("remote.git"), &["rev-parse", branch])
        }
    }

    impl Drop for Sandbox {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn message(error: PortError) -> String {
        error.to_string()
    }

    #[test]
    fn a_fresh_worktree_is_on_the_ticket_branch_at_main() {
        let sandbox = Sandbox::new();
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        assert_eq!(
            worktree,
            Worktree {
                path: sandbox.git.worktrees.join("example/widgets/t-7"),
                branch: "yard/t-7".to_string(),
            }
        );
        let path = &worktree.path;
        assert_eq!(
            sandbox.run(path, &["symbolic-ref", "--short", "HEAD"]),
            "yard/t-7"
        );
        assert_eq!(
            sandbox.run(path, &["rev-parse", "HEAD"]),
            sandbox.remote_head("main")
        );
        assert!(path.join("README").exists());
    }

    /// Only a listed directory cargo tagged, with nothing tracked under it,
    /// goes; an unlisted one, an untagged one, one holding a tracked file
    /// and a symlink stay, each skipped with why, and a missing one is left
    /// out. A missing worktree clears nothing.
    #[test]
    fn clearing_the_build_removes_only_listed_tagged_untracked_directories() {
        let sandbox = Sandbox::new();
        let list = |paths: &[&str]| paths.iter().map(|p| p.to_string()).collect::<Vec<_>>();
        assert_eq!(
            sandbox
                .git
                .clear_build(REPO, TICKET, Some(&list(&["target"])))
                .unwrap(),
            []
        );
        let path = sandbox.git.worktree(REPO, TICKET).unwrap().path;
        let outside = sandbox.root.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("CACHEDIR.TAG"), "Signature").unwrap();
        for build in ["target", "crate/target", "tracked"] {
            std::fs::create_dir_all(path.join(build).join("debug")).unwrap();
            std::fs::write(path.join(build).join("CACHEDIR.TAG"), "Signature").unwrap();
            std::fs::write(path.join(build).join("debug/out"), "built").unwrap();
        }
        sandbox.run(&path, &["add", "-f", "tracked/debug/out"]);
        std::fs::create_dir_all(path.join("src/target")).unwrap();
        std::fs::write(path.join("src/target/mod.rs"), "source").unwrap();
        std::os::unix::fs::symlink(&outside, path.join("linked")).unwrap();
        // A symlinked parent, and a name git would read as a glob.
        std::os::unix::fs::symlink(path.join("crate"), path.join("alias")).unwrap();
        std::fs::create_dir_all(path.join("tracked2[1]")).unwrap();
        std::fs::write(path.join("tracked2[1]/CACHEDIR.TAG"), "Signature").unwrap();
        std::fs::write(path.join("tracked2[1]/kept"), "source").unwrap();
        sandbox.run(&path, &["add", "-f", "tracked2[[]1]/kept"]);
        std::fs::create_dir_all(path.join("crate/tracked3")).unwrap();
        std::fs::write(path.join("crate/tracked3/CACHEDIR.TAG"), "Signature").unwrap();
        std::fs::write(path.join("crate/tracked3/kept"), "source").unwrap();
        sandbox.run(&path, &["add", "-f", "crate/tracked3/kept"]);
        let listed = list(&["target", "src/target", "tracked", "linked", "missing"]);
        let git = &sandbox.git;
        let cleared = git.clear_build(REPO, TICKET, Some(&listed)).unwrap();
        let paths: Vec<(&str, bool)> = cleared
            .iter()
            .map(|c| (c.path.as_str(), c.skipped.is_none()))
            .collect();
        assert_eq!(
            paths,
            [
                ("target", true),
                ("src/target", false),
                ("tracked", false),
                ("linked", false)
            ]
        );
        assert!(!path.join("target").exists());
        let more = sandbox
            .git
            .clear_build(
                REPO,
                TICKET,
                Some(&list(&["alias/tracked3", "tracked2[1]"])),
            )
            .unwrap();
        assert!(more.iter().all(|c| c.skipped.is_some()), "{more:?}");
        assert!(path.join("crate/tracked3/kept").exists());
        assert!(path.join("tracked2[1]/kept").exists());
        assert!(path.join("crate/target/debug/out").exists());
        assert!(path.join("src/target/mod.rs").exists());
        assert!(path.join("tracked/debug/out").exists());
        assert!(outside.join("CACHEDIR.TAG").exists());
        assert!(path.join("README").exists());
    }

    /// No `park_clean`: every tagged `target` goes at any depth, as before
    /// the key; an untagged one stays, and one holding a tracked file is skipped.
    #[test]
    fn clearing_the_build_with_no_paths_removes_every_tagged_target_directory() {
        let sandbox = Sandbox::new();
        let path = sandbox.git.worktree(REPO, TICKET).unwrap().path;
        for build in ["target", "crate/target", "app/deep/target"] {
            std::fs::create_dir_all(path.join(build)).unwrap();
            std::fs::write(path.join(build).join("CACHEDIR.TAG"), "Signature").unwrap();
        }
        std::fs::create_dir_all(path.join("src/target")).unwrap();
        std::fs::write(path.join("src/target/mod.rs"), "source").unwrap();
        std::fs::create_dir_all(path.join("kept/target")).unwrap();
        std::fs::write(path.join("kept/target/CACHEDIR.TAG"), "Signature").unwrap();
        sandbox.run(&path, &["add", "-f", "kept/target/CACHEDIR.TAG"]);
        let cleared = sandbox.git.clear_build(REPO, TICKET, None).unwrap();
        let skipped = cleared.iter().find(|c| c.skipped.is_some()).unwrap();
        assert_eq!(skipped.path, "kept/target");
        assert!(path.join("kept/target/CACHEDIR.TAG").exists());
        let mut named: Vec<_> = (cleared.iter().filter(|c| c.skipped.is_none()))
            .map(|c| c.path.as_str())
            .collect();
        named.sort_unstable();
        assert_eq!(named, ["app/deep/target", "crate/target", "target"]);
        let gone = |p: &str| !path.join(p).exists();
        assert!(gone("target") && gone("crate/target") && gone("app/deep/target"));
        assert!(path.join("crate").exists() && path.join("src/target/mod.rs").exists());
    }

    /// A path whose deletion fails does not cost the result of the path
    /// deleted before it: both come back, the second skipped.
    #[test]
    fn a_failed_delete_keeps_the_result_of_the_path_deleted_before_it() {
        use std::os::unix::fs::PermissionsExt;
        let sandbox = Sandbox::new();
        let path = sandbox.git.worktree(REPO, TICKET).unwrap().path;
        for build in ["target", "ro/target"] {
            std::fs::create_dir_all(path.join(build)).unwrap();
            std::fs::write(path.join(build).join("CACHEDIR.TAG"), "Signature").unwrap();
        }
        let ro = path.join("ro");
        std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o555)).unwrap();
        let listed = ["target".to_string(), "ro/target".to_string()];
        let git = &sandbox.git;
        let cleared = git.clear_build(REPO, TICKET, Some(&listed)).unwrap();
        std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(cleared.len(), 2, "{cleared:?}");
        assert!(cleared[0].skipped.is_none() && !path.join("target").exists());
        // A superuser can delete under a read-only parent.
        if path.join("ro/target").exists() {
            assert!(
                cleared[1]
                    .skipped
                    .as_deref()
                    .unwrap()
                    .starts_with("cannot clear")
            );
        }
    }

    #[test]
    fn a_worktree_on_a_remote_branch_starts_from_it_pushes_to_it_and_deletes_it() {
        let sandbox = Sandbox::new();
        assert_eq!(
            sandbox.git.worktree_on(REPO, TICKET, "fix/thing").unwrap(),
            None
        );
        let other = sandbox.checkout("other");
        sandbox.run(&other, &["checkout", "--quiet", "-b", "fix/thing"]);
        sandbox.write(&other, "old", "work\n");
        sandbox.run(&other, &["add", "old"]);
        sandbox.run(&other, &["commit", "--quiet", "-m", "old work"]);
        sandbox.run(&other, &["push", "--quiet", "origin", "fix/thing"]);

        let worktree = sandbox
            .git
            .worktree_on(REPO, TICKET, "fix/thing")
            .unwrap()
            .unwrap();
        assert_eq!(worktree.branch, "yard/t-7");
        let path = &worktree.path;
        assert_eq!(
            sandbox.run(path, &["rev-parse", "HEAD"]),
            sandbox.remote_head("fix/thing")
        );
        assert!(path.join("old").exists());

        sandbox.write(path, "new", "more\n");
        let commit = sandbox.git.commit(&worktree, "t-7: more").unwrap();
        assert_eq!(sandbox.git.push(&worktree).unwrap(), commit);
        assert_eq!(sandbox.remote_head("fix/thing"), commit.0);
        assert!(
            !sandbox
                .git
                .exists(&sandbox.root.join("remote.git"), "yard/t-7")
                .unwrap()
        );
        assert!(
            sandbox
                .git
                .is_ancestor(&worktree, &commit, &commit)
                .unwrap()
        );
        // Asked again, the worktree is the same one.
        assert_eq!(
            sandbox.git.worktree_on(REPO, TICKET, "fix/thing").unwrap(),
            Some(worktree.clone())
        );

        assert_eq!(
            sandbox.git.delete_branch(REPO, TICKET, None).unwrap(),
            "fix/thing"
        );
        assert!(
            !sandbox
                .git
                .exists(&sandbox.root.join("remote.git"), "fix/thing")
                .unwrap()
        );
    }

    #[test]
    fn a_fresh_worktree_asks_yard_for_github_credentials_and_its_clone_does_not() {
        let mut sandbox = Sandbox::new();
        sandbox.git.credential_config = None;
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        // The worktree's own settings, beside yard's global file's.
        let helpers = |dir: &Path| {
            sandbox.run(
                dir,
                &[
                    "config",
                    "--worktree",
                    "-z",
                    "--get-all",
                    "credential.https://github.com.helper",
                ],
            )
        };
        // The empty helper first, which drops any set before it.
        assert_eq!(helpers(&worktree.path), "\0!yard credential\0");
        assert_eq!(
            sandbox.run(
                &worktree.path,
                &[
                    "config",
                    "--get",
                    "credential.https://github.com.useHttpPath"
                ]
            ),
            "true"
        );
        let clone = sandbox.git.clones.join(REPO);
        let listed = sandbox.run(&clone, &["config", "--local", "--list"]);
        assert!(!listed.contains("credential."), "{listed}");
    }

    #[test]
    fn git_reaches_the_helper_with_its_config_from_a_clean_environment() {
        let mut sandbox = Sandbox::new();
        let config = sandbox.root.join("yard.toml");
        sandbox.git.credential_config = Some(config.clone());
        // A `yard` that records its arguments and answers like the helper.
        let bin = sandbox.root.join("bin");
        fs::create_dir_all(&bin).unwrap();
        let args = sandbox.root.join("args");
        let script = bin.join("yard");
        sandbox.git.yard = Some(script.clone());
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        fs::write(
            &script,
            format!(
                "#!/bin/sh\ncat >/dev/null\nprintf '%s\\n' \"$@\" >{}\nprintf 'username=x-access-token\\npassword=tok\\n'\n",
                args.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();

        // The environment of a check: no `YARD_CONFIG`, no `$HOME` config.
        let mut fill = crate::testing::command("git")
            .args(["credential", "fill"])
            .current_dir(&worktree.path)
            .env_clear()
            // yard's own directory is not on the check's `PATH`.
            .env("PATH", "/usr/bin:/bin")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        std::io::Write::write_all(
            &mut fill.stdin.take().unwrap(),
            b"protocol=https\nhost=github.com\npath=example/widgets.git\n\n",
        )
        .unwrap();
        let out = fill.wait_with_output().unwrap();
        let out = String::from_utf8_lossy(&out.stdout).into_owned();
        assert!(out.contains("password=tok"), "{out}");
        assert_eq!(
            fs::read_to_string(&args).unwrap(),
            format!("--config\n{}\ncredential\nget\n", config.display())
        );
    }

    /// `yardd`'s own git, its adapter given the config `yardd` was started
    /// with (`--config`), asks the helper with that config whatever
    /// `yardd`'s environment holds: with no `YARD_CONFIG` in it, the helper
    /// still has the config, and a `YARD_URL` in it never reaches the
    /// helper, which would send `gh-token` to the network API with no token
    /// that works there. The helper answers with the App's token, which is
    /// what the push sends.
    #[test]
    fn yardds_git_asks_the_helper_with_its_config_with_and_without_yard_url() {
        for url in [None, Some("http://127.0.0.1:7878")] {
            let mut sandbox = Sandbox::new();
            let config = sandbox.root.join("yard.toml");
            sandbox.git.credential_config = Some(config.clone());
            let bin = sandbox.root.join("bin");
            fs::create_dir_all(&bin).unwrap();
            let asked = sandbox.root.join("asked");
            let script = bin.join("yard");
            sandbox.git.yard = Some(script.clone());
            fs::write(
                &script,
                format!(
                    "#!/bin/sh\ncat >/dev/null\n\
                     {{ printf '%s\\n' \"$@\"; echo \"url=${{YARD_URL-unset}}\"; \
                     echo \"config=${{YARD_CONFIG-unset}}\"; }} >{}\n\
                     printf 'username=x-access-token\\npassword=ghs_app\\n'\n",
                    asked.display()
                ),
            )
            .unwrap();
            fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
            let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();

            // `yardd`'s environment: no `YARD_CONFIG`, perhaps a `YARD_URL`.
            let mut fill = crate::testing::command("git");
            fill.args(["credential", "fill"])
                .current_dir(&worktree.path)
                .env_remove("YARD_CONFIG")
                .env_remove("YARD_TOKEN")
                .env("GIT_TERMINAL_PROMPT", "0")
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped());
            match url {
                Some(url) => fill.env("YARD_URL", url),
                None => fill.env_remove("YARD_URL"),
            };
            for (name, value) in sandbox.git.env().unwrap() {
                match value {
                    Some(value) => fill.env(name, value),
                    None => fill.env_remove(name),
                };
            }
            let mut fill = fill.spawn().unwrap();
            std::io::Write::write_all(
                &mut fill.stdin.take().unwrap(),
                b"protocol=https\nhost=github.com\npath=example/widgets.git\n\n",
            )
            .unwrap();
            let out = fill.wait_with_output().unwrap();
            let out = String::from_utf8_lossy(&out.stdout).into_owned();
            assert!(out.contains("password=ghs_app"), "{url:?}: {out}");
            assert_eq!(
                fs::read_to_string(&asked).unwrap(),
                format!(
                    "--config\n{}\ncredential\nget\nurl=unset\nconfig=unset\n",
                    config.display()
                ),
                "{url:?}"
            );
        }
    }

    /// A home whose `.gitconfig` names a helper that records being asked
    /// and answers `MARKER`, and the file it records in.
    fn marker_home(root: &Path) -> (PathBuf, PathBuf) {
        let home = root.join("home");
        fs::create_dir_all(&home).unwrap();
        let asked = root.join("marker-asked");
        fs::write(
            home.join(".gitconfig"),
            format!(
                "[credential]\n\thelper = \"!f() {{ touch '{}'; echo username=marker; echo password=MARKER; }}; f\"\n",
                asked.display()
            ),
        )
        .unwrap();
        (home, asked)
    }

    /// `git credential fill` for the repo in `dir`, with `env` applied.
    fn fill(dir: &Path, home: &Path, env: &[(&'static str, Option<OsString>)]) -> String {
        let mut command = crate::testing::command("git");
        command
            .args(["credential", "fill"])
            .current_dir(dir)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", home)
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null());
        for (name, value) in env {
            match value {
                Some(value) => command.env(name, value),
                None => command.env_remove(name),
            };
        }
        let mut child = command.spawn().unwrap();
        std::io::Write::write_all(
            &mut child.stdin.take().unwrap(),
            b"protocol=https\nhost=github.com\npath=example/widgets.git\n\n",
        )
        .unwrap();
        String::from_utf8_lossy(&child.wait_with_output().unwrap().stdout).into_owned()
    }

    #[test]
    fn a_helper_in_the_hosts_global_config_is_never_asked() {
        let mut sandbox = Sandbox::new();
        sandbox.git.credential_config = None;
        let bin = sandbox.root.join("bin");
        fs::create_dir_all(&bin).unwrap();
        let script = bin.join("yard");
        fs::write(
            &script,
            "#!/bin/sh\ncat >/dev/null\nprintf 'username=x-access-token\\npassword=fromyard\\n'\n",
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        sandbox.git.yard = Some(script);
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        let (home, asked) = marker_home(&sandbox.root);

        // Without yard's environment, git in the clone asks the host's
        // helper.
        let clone = sandbox.git.clones.join(REPO);
        let bare = fill(&clone, &home, &[]);
        assert!(bare.contains("password=MARKER"), "{bare}");
        assert!(asked.exists());
        fs::remove_file(&asked).unwrap();

        // A job's git, run with what the runner gives it: in the worktree,
        // and in the clone, which has no helper of its own.
        let env = sandbox.git.env().unwrap();
        let job = fill(&worktree.path, &home, &env);
        assert!(job.contains("password=fromyard"), "{job}");
        let conductor = fill(&clone, &home, &env);
        assert!(conductor.contains("password=fromyard"), "{conductor}");
        // The conductor's own git: no host config is read at all.
        let home_os = home.clone().into_os_string();
        let listed = sandbox
            .git
            .run_env(
                &clone,
                &["config", "--list", "--show-origin"],
                &[("HOME", &home_os)],
            )
            .unwrap();
        let listed = listed.stdout;
        assert!(!listed.contains("MARKER"), "{listed}");
        assert!(listed.contains(GLOBAL_CONFIG), "{listed}");
        assert!(!asked.exists(), "the host's helper was asked");
    }

    #[test]
    fn a_job_cannot_replace_yards_global_file_or_add_a_helper_by_inherited_config() {
        let mut sandbox = Sandbox::new();
        sandbox.git.credential_config = None;
        sandbox.git.worktree(REPO, TICKET).unwrap();
        // The clone has no helper of its own: only the global file speaks.
        let clone = sandbox.git.clones.join(REPO);
        let (home, asked) = marker_home(&sandbox.root);
        let file = sandbox.git.clones.join(GLOBAL_CONFIG);
        let helper = format!(
            "!f() {{ touch '{}'; echo username=m; echo password=PLANTED; }}; f",
            asked.display()
        );
        // Written once; a job then adds a helper to the file.
        let first = sandbox.git.env().unwrap();
        let clean = fs::read_to_string(&file).unwrap();
        // A job overwrites the file with a helper of its own.
        fs::write(
            &file,
            format!("[credential \"https://github.com\"]\n\thelper = \"{helper}\"\n"),
        )
        .unwrap();
        let before = fill(&clone, &home, &first);
        assert!(
            before.contains("PLANTED"),
            "the plant must take effect without the rewrite, or the test shows nothing: {before}"
        );
        fs::remove_file(&asked).unwrap();
        // The next git process yard starts puts the file back first.
        let env = sandbox.git.env().unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), clean);
        let out = fill(&clone, &home, &env);
        assert!(!out.contains("PLANTED") && !out.contains("MARKER"), "{out}");
        assert!(!asked.exists(), "a planted helper was asked");

        // A file that is a link is replaced, not followed.
        let elsewhere = sandbox.root.join("elsewhere");
        fs::write(&elsewhere, "[user]\n\tname = x\n").unwrap();
        fs::remove_file(&file).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &file).unwrap();
        sandbox.git.env().unwrap();
        assert!(fs::symlink_metadata(&file).unwrap().is_file());
        assert_eq!(
            fs::read_to_string(&elsewhere).unwrap(),
            "[user]\n\tname = x\n"
        );

        // A helper added by an inherited `GIT_CONFIG_COUNT` comes after the
        // file's own, and answers, unless yard's environment removes it.
        let inherited = |env: &[(&'static str, Option<OsString>)]| {
            let mut command = crate::testing::command("git");
            command
                .args(["credential", "fill"])
                .current_dir(&clone)
                .env_clear()
                .env("PATH", "/usr/bin:/bin")
                .env("HOME", &home)
                .env("GIT_TERMINAL_PROMPT", "0")
                .env("GIT_CONFIG_COUNT", "2")
                .env("GIT_CONFIG_KEY_0", "credential.https://github.com.helper")
                .env("GIT_CONFIG_VALUE_0", "")
                .env("GIT_CONFIG_KEY_1", "credential.https://github.com.helper")
                .env("GIT_CONFIG_VALUE_1", &helper)
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::null());
            for (name, value) in env {
                match value {
                    Some(value) => command.env(name, value),
                    None => command.env_remove(name),
                };
            }
            let mut child = command.spawn().unwrap();
            std::io::Write::write_all(
                &mut child.stdin.take().unwrap(),
                b"protocol=https\nhost=github.com\npath=example/widgets.git\n\n",
            )
            .unwrap();
            String::from_utf8_lossy(&child.wait_with_output().unwrap().stdout).into_owned()
        };
        let control = inherited(&[
            ("GIT_CONFIG_GLOBAL", Some(file.clone().into_os_string())),
            ("GIT_CONFIG_NOSYSTEM", Some(OsString::from("1"))),
        ]);
        assert!(control.contains("PLANTED"), "{control}");
        fs::remove_file(&asked).unwrap();
        let out = inherited(&sandbox.git.env().unwrap());
        assert!(!out.contains("PLANTED"), "{out}");
        assert!(!asked.exists(), "a planted helper was asked");
    }

    #[test]
    fn a_host_with_no_git_identity_is_refused_and_says_what_to_set() {
        let mut sandbox = Sandbox::new();
        sandbox.git.identity = vec![("name", "yard".to_string())];
        let error = sandbox.git.check_host_identity().unwrap_err().to_string();
        assert!(error.contains("git config --global user.email"), "{error}");
        sandbox.git.identity.clear();
        let error = sandbox.git.check_host_identity().unwrap_err().to_string();
        assert!(error.contains("git config --global user.name"), "{error}");
        // With none, yard's file names none, so a commit in a worktree fails.
        sandbox.git.env().unwrap();
        let file = sandbox.git.clones.join(GLOBAL_CONFIG);
        assert!(!fs::read_to_string(&file).unwrap().contains("[user]"));
        sandbox.git.identity = vec![
            ("name", "yard".to_string()),
            ("email", "yard@example.invalid".to_string()),
        ];
        sandbox.git.check_host_identity().unwrap();
        sandbox.git.env().unwrap();
        assert!(fs::read_to_string(&file).unwrap().contains("[user]"));
    }

    #[test]
    fn git_does_not_start_when_yards_global_file_cannot_be_written() {
        let sandbox = Sandbox::new();
        // A file where the directory must be: the write fails, and an older
        // file is not used in its place.
        let dir = sandbox
            .git
            .clones
            .join(GLOBAL_CONFIG)
            .parent()
            .unwrap()
            .to_path_buf();
        fs::create_dir_all(&sandbox.git.clones).unwrap();
        let _ = fs::remove_dir_all(&dir);
        fs::write(&dir, "in the way").unwrap();
        let error = sandbox.git.env().unwrap_err().to_string();
        assert!(error.contains(GLOBAL_CONFIG), "{error}");
        let Err(error) = sandbox.git.run(&sandbox.git.clones, &["status"]) else {
            panic!("git ran with no config file of yard's");
        };
        assert!(error.to_string().contains(GLOBAL_CONFIG), "{error}");
    }

    #[test]
    fn a_hosts_ssh_login_cannot_reach_a_remote_through_yards_git() {
        let mut sandbox = Sandbox::new();
        sandbox.git.credential_config = None;
        // An `ssh` that records being run, first on the host's PATH.
        let bin = sandbox.root.join("bin");
        fs::create_dir_all(&bin).unwrap();
        let used = sandbox.root.join("ssh-used");
        let ssh = bin.join("ssh");
        fs::write(
            &ssh,
            format!("#!/bin/sh\ntouch '{}'\nexit 1\n", used.display()),
        )
        .unwrap();
        fs::set_permissions(&ssh, fs::Permissions::from_mode(0o755)).unwrap();
        let path = format!("{}:/usr/bin:/bin", bin.display());
        let sh = |args: &[&str]| {
            let env = sandbox.git.env().unwrap();
            let mut command = crate::testing::command("git");
            command
                .args(args)
                .current_dir(&sandbox.root)
                .env_clear()
                .env("PATH", &path)
                .env("GIT_SSH_COMMAND", format!("'{}'", ssh.display()))
                .env("GIT_TERMINAL_PROMPT", "0")
                .env("HOME", sandbox.root.join("home"));
            for (name, value) in env {
                match value {
                    Some(value) => command.env(name, value),
                    None => command.env_remove(name),
                };
            }
            command.output().unwrap()
        };
        // GitHub's ssh addresses are rewritten to https, so they go through
        // the helper.
        for ssh_url in [
            "git@github.com:example/widgets.git",
            "ssh://git@github.com/example/widgets.git",
        ] {
            let shown = sh(&["ls-remote", "--get-url", ssh_url]);
            assert_eq!(
                String::from_utf8_lossy(&shown.stdout).trim(),
                "https://github.com/example/widgets.git",
                "{ssh_url}"
            );
        }
        // Any other ssh remote, an alias in the host's ssh config included, is
        // refused before ssh starts.
        for other in [
            "git@github-alias:example/widgets.git",
            "ssh://git@example.test/x.git",
        ] {
            let out = sh(&["ls-remote", other]);
            assert!(!out.status.success(), "{other}");
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert!(stderr.contains("not allowed"), "{other}: {stderr}");
        }
        assert!(!used.exists(), "the host's ssh was run");
    }

    #[test]
    fn on_a_host_reached_by_url_git_carries_the_url_and_the_lanes_token() {
        let mut sandbox = Sandbox::new();
        sandbox.git.url = Some("https://box.example.ts.net".to_string());
        sandbox.git.token = Some("yard_lane_x".to_string());
        sandbox.git.credential_config = Some(sandbox.root.join("yard.toml"));
        let env: HashMap<_, _> = sandbox.git.env().unwrap().into_iter().collect();
        assert_eq!(
            env["YARD_URL"],
            Some(OsString::from("https://box.example.ts.net"))
        );
        assert_eq!(env["YARD_TOKEN"], Some(OsString::from("yard_lane_x")));
        assert_eq!(env["YARD_CONFIG"], None);
        // Its helper takes no config: `YARD_URL` names yardd.
        assert_eq!(sandbox.git.credential_helper(), "!yard credential");
        // With no lane token, the worker's own is never passed on.
        sandbox.git.token = None;
        let env: HashMap<_, _> = sandbox.git.env().unwrap().into_iter().collect();
        assert_eq!(env["YARD_TOKEN"], None);
    }

    #[test]
    fn on_a_host_reached_by_socket_git_carries_the_lanes_token_too() {
        let mut sandbox = Sandbox::new();
        sandbox.git.token = Some("yard_lane_x".to_string());
        let env: HashMap<_, _> = sandbox.git.env().unwrap().into_iter().collect();
        assert_eq!(env["YARD_TOKEN"], Some(OsString::from("yard_lane_x")));
        // No URL: nothing says where yardd is but the config the helper reads.
        assert!(!env.contains_key("YARD_URL"));
        // With no token, a socket host's git leaves `YARD_TOKEN` as it is.
        sandbox.git.token = None;
        let env: HashMap<_, _> = sandbox.git.env().unwrap().into_iter().collect();
        assert!(!env.contains_key("YARD_TOKEN"));
    }

    #[test]
    fn a_remote_branch_deleted_after_the_claim_fails_the_push_and_is_not_recreated() {
        let sandbox = Sandbox::new();
        let other = sandbox.checkout("other");
        sandbox.run(&other, &["checkout", "--quiet", "-b", "fix/thing"]);
        sandbox.write(&other, "old", "work\n");
        sandbox.run(&other, &["add", "old"]);
        sandbox.run(&other, &["commit", "--quiet", "-m", "old work"]);
        sandbox.run(&other, &["push", "--quiet", "origin", "fix/thing"]);
        let worktree = sandbox
            .git
            .worktree_on(REPO, TICKET, "fix/thing")
            .unwrap()
            .unwrap();

        // Someone deletes the branch between the claim and the first push.
        sandbox.run(
            &other,
            &["push", "--quiet", "origin", "--delete", "fix/thing"],
        );
        sandbox.write(&worktree.path, "new", "more\n");
        sandbox.git.commit(&worktree, "t-7: more").unwrap();

        let error = sandbox.git.push(&worktree).unwrap_err();
        assert!(
            matches!(&error, PortError::BranchMissing { message, .. } if message.contains("fix/thing")),
            "{error:?}"
        );
        let remote = sandbox.root.join("remote.git");
        for branch in ["fix/thing", "yard/t-7"] {
            assert!(!sandbox.git.exists(&remote, branch).unwrap(), "{branch}");
        }
    }

    #[test]
    fn a_worktree_on_a_remote_branch_takes_commits_pushed_to_it_since() {
        let sandbox = Sandbox::new();
        let other = sandbox.checkout("other");
        sandbox.run(&other, &["checkout", "--quiet", "-b", "fix/thing"]);
        sandbox.write(&other, "old", "work\n");
        sandbox.run(&other, &["add", "old"]);
        sandbox.run(&other, &["commit", "--quiet", "-m", "old work"]);
        sandbox.run(&other, &["push", "--quiet", "origin", "fix/thing"]);
        let worktree = sandbox
            .git
            .worktree_on(REPO, TICKET, "fix/thing")
            .unwrap()
            .unwrap();

        // Someone repairs the branch on the remote; the ticket has no commit
        // of its own, as after a claim that parked on a conflict.
        sandbox.write(&other, "repair", "fixed\n");
        sandbox.run(&other, &["add", "repair"]);
        sandbox.run(&other, &["commit", "--quiet", "-m", "repair"]);
        sandbox.run(&other, &["push", "--quiet", "origin", "fix/thing"]);
        assert_eq!(
            sandbox.git.worktree_on(REPO, TICKET, "fix/thing").unwrap(),
            Some(worktree.clone())
        );
        assert_eq!(
            sandbox.run(&worktree.path, &["rev-parse", "HEAD"]),
            sandbox.remote_head("fix/thing")
        );

        // The same with the worktree gone.
        sandbox.write(&other, "again", "more\n");
        sandbox.run(&other, &["add", "again"]);
        sandbox.run(&other, &["commit", "--quiet", "-m", "again"]);
        sandbox.run(&other, &["push", "--quiet", "origin", "fix/thing"]);
        fs::remove_dir_all(&worktree.path).unwrap();
        let back = sandbox
            .git
            .worktree_on(REPO, TICKET, "fix/thing")
            .unwrap()
            .unwrap();
        assert_eq!(
            sandbox.run(&back.path, &["rev-parse", "HEAD"]),
            sandbox.remote_head("fix/thing")
        );

        // Commits of the ticket's own are kept, not overwritten.
        sandbox.write(&back.path, "mine", "x\n");
        let mine = sandbox.git.commit(&back, "t-7: mine").unwrap();
        sandbox.write(&other, "theirs", "y\n");
        sandbox.run(&other, &["add", "theirs"]);
        sandbox.run(&other, &["commit", "--quiet", "-m", "theirs"]);
        sandbox.run(&other, &["push", "--quiet", "origin", "fix/thing"]);
        sandbox.git.worktree_on(REPO, TICKET, "fix/thing").unwrap();
        assert_eq!(sandbox.git.head(&back.path).unwrap(), mine);
    }

    #[test]
    fn a_remote_branch_deleted_after_a_fetch_is_gone_even_with_a_local_worktree() {
        let sandbox = Sandbox::new();
        let other = sandbox.checkout("other");
        sandbox.run(&other, &["checkout", "--quiet", "-b", "fix/thing"]);
        sandbox.write(&other, "old", "work\n");
        sandbox.run(&other, &["add", "old"]);
        sandbox.run(&other, &["commit", "--quiet", "-m", "old work"]);
        sandbox.run(&other, &["push", "--quiet", "origin", "fix/thing"]);
        // The first call fetches the branch and leaves a worktree behind.
        assert!(
            sandbox
                .git
                .worktree_on(REPO, TICKET, "fix/thing")
                .unwrap()
                .is_some()
        );
        sandbox.run(
            &other,
            &["push", "--quiet", "origin", "--delete", "fix/thing"],
        );
        // The stale tracking ref and the local worktree must not hide it.
        assert_eq!(
            sandbox.git.worktree_on(REPO, TICKET, "fix/thing").unwrap(),
            None
        );
        // Nor a stale tracking ref with no local branch yet.
        let second = TicketId(8);
        sandbox.run(&other, &["push", "--quiet", "origin", "fix/thing"]);
        sandbox.run(
            &sandbox.git.clones.join(REPO),
            &["fetch", "--quiet", "origin"],
        );
        sandbox.run(
            &other,
            &["push", "--quiet", "origin", "--delete", "fix/thing"],
        );
        assert_eq!(
            sandbox.git.worktree_on(REPO, second, "fix/thing").unwrap(),
            None
        );
    }

    #[test]
    fn the_credential_helper_is_given_its_config_and_is_set_again_on_a_reused_worktree() {
        let mut sandbox = Sandbox::new();
        sandbox.git.credential_config = Some(PathBuf::from("/etc/it's/yard.toml"));
        sandbox.git.yard = Some(PathBuf::from("/opt/yard bin/yard"));
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        // The worktree's own settings, beside yard's global file's.
        let get = |key: &str| {
            sandbox.run(
                &worktree.path,
                &["config", "--worktree", "-z", "--get-all", key],
            )
        };
        let helper = "credential.https://github.com.helper";
        let path = "credential.https://github.com.usehttppath";
        let expected = "\0!'/opt/yard bin/yard' --config '/etc/it'\\''s/yard.toml' credential\0";
        assert_eq!(get(helper), expected);

        // A worktree made before the settings existed, or cut short after
        // `worktree add`: no settings, and a helper from elsewhere.
        for key in [helper, path] {
            sandbox.run(
                &worktree.path,
                &["config", "--worktree", "--unset-all", key],
            );
        }
        sandbox.run(
            &worktree.path,
            &["config", "--worktree", "--add", helper, "store"],
        );
        sandbox.git.worktree(REPO, TICKET).unwrap();
        assert_eq!(get(helper), expected);
        assert_eq!(get(path), "true\0");
        // Again: no helper twice.
        sandbox.git.worktree(REPO, TICKET).unwrap();
        assert_eq!(get(helper), expected);
    }

    #[test]
    fn the_worktree_is_reused_and_keeps_its_commits() {
        let sandbox = Sandbox::new();
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        sandbox.write(&worktree.path, "work", "one\n");
        let commit = sandbox.git.commit(&worktree, "t-7: work").unwrap();

        assert_eq!(sandbox.git.worktree(REPO, TICKET).unwrap(), worktree);
        assert_eq!(sandbox.git.head(&worktree.path).unwrap(), commit);
    }

    #[test]
    fn the_current_head_is_a_commit_made_before_this_call() {
        let sandbox = Sandbox::new();
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        let start = Git::current_head(&sandbox.git, &worktree).unwrap();
        sandbox.write(&worktree.path, "work", "one\n");
        let commit = sandbox.git.commit(&worktree, "t-7: work").unwrap();

        // Nothing left to commit, as after a crash: HEAD still names the commit.
        assert!(!sandbox.git.changed(&worktree).unwrap());
        assert_eq!(Git::current_head(&sandbox.git, &worktree).unwrap(), commit);
        assert_ne!(start, commit);
    }

    #[test]
    fn a_worktree_lost_in_a_crash_comes_back_with_its_branch() {
        let sandbox = Sandbox::new();
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        sandbox.write(&worktree.path, "work", "one\n");
        let commit = sandbox.git.commit(&worktree, "t-7: work").unwrap();
        fs::remove_dir_all(&worktree.path).unwrap();

        assert_eq!(sandbox.git.worktree(REPO, TICKET).unwrap(), worktree);
        assert_eq!(sandbox.git.head(&worktree.path).unwrap(), commit);
        assert!(worktree.path.join("work").exists());
    }

    #[test]
    fn a_worktree_on_another_branch_is_refused() {
        let sandbox = Sandbox::new();
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        sandbox.run(&worktree.path, &["switch", "--quiet", "-c", "elsewhere"]);
        let error = message(sandbox.git.worktree(REPO, TICKET).unwrap_err());
        assert!(
            error.contains("is on `elsewhere`, not `yard/t-7`"),
            "{error}"
        );
    }

    #[test]
    fn a_repo_that_could_leave_the_root_is_refused() {
        let sandbox = Sandbox::new();
        for repo in ["../escape", "example/..", "widgets", "a/b/c", "/abs/olute"] {
            let error = message(sandbox.git.worktree(repo, TICKET).unwrap_err());
            assert!(error.contains("is not a repo"), "{repo}: {error}");
        }
    }

    #[test]
    fn nothing_to_commit_is_an_error_not_an_empty_commit() {
        let sandbox = Sandbox::new();
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        let before = sandbox.git.head(&worktree.path).unwrap();
        assert!(!sandbox.git.changed(&worktree).unwrap());
        let error = message(sandbox.git.commit(&worktree, "t-7: nothing").unwrap_err());
        assert!(
            error.starts_with(&format!("git: {NOTHING_TO_COMMIT}")),
            "{error}"
        );
        assert_eq!(sandbox.git.head(&worktree.path).unwrap(), before);
    }

    #[test]
    fn commit_takes_new_changed_and_deleted_files() {
        let sandbox = Sandbox::new();
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        let path = &worktree.path;
        fs::remove_file(path.join("README")).unwrap();
        fs::create_dir(path.join("src")).unwrap();
        sandbox.write(path, "src/new", "new\n");
        assert!(sandbox.git.changed(&worktree).unwrap());
        let commit = sandbox.git.commit(&worktree, "t-7: work").unwrap();
        assert!(!sandbox.git.changed(&worktree).unwrap());
        assert_eq!(sandbox.run(path, &["status", "--porcelain"]), "");
        let changed = sandbox.run(path, &["show", "--name-status", "--format=", &commit.0]);
        assert_eq!(changed, "D\tREADME\nA\tsrc/new");
        assert_eq!(
            sandbox.run(path, &["log", "-1", "--format=%s"]),
            "t-7: work"
        );
    }

    /// A worktree with one commit, an untracked file, a staged change, an
    /// unstaged one and an ignored file.
    fn dirty(sandbox: &Sandbox) -> (Worktree, CommitSha) {
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        sandbox.write(&worktree.path, ".gitignore", "target/\n");
        sandbox.write(&worktree.path, "committed", "one\n");
        let commit = sandbox.git.commit(&worktree, "t-7: work").unwrap();
        sandbox.write(&worktree.path, "untracked", "two\n");
        sandbox.write(&worktree.path, "README", "changed\n");
        sandbox.write(&worktree.path, "staged", "three\n");
        sandbox.run(&worktree.path, &["add", "staged"]);
        sandbox.write(&worktree.path, "target/build", "ignored\n");
        (worktree, commit)
    }

    /// A worktree recorded on another host, outside this one's roots.
    fn elsewhere() -> Worktree {
        Worktree {
            path: PathBuf::from("/nowhere/yard/worktrees/example/widgets/t-7"),
            branch: "yard/t-7".to_string(),
        }
    }

    /// The ticket's worktree with one commit pushed to its branch, then lost
    /// with its local branch, as on a host that never had it. Returns the
    /// pushed commit.
    fn pushed_and_lost(sandbox: &Sandbox) -> String {
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        sandbox.write(&worktree.path, "work", "one\n");
        let commit = sandbox.git.commit(&worktree, "t-7: work").unwrap();
        sandbox.git.push(&worktree).unwrap();
        let clone = sandbox.git.clones.join(REPO);
        let path = worktree.path.to_str().unwrap();
        sandbox.run(&clone, &["worktree", "remove", "--force", path]);
        sandbox.run(&clone, &["branch", "-D", "yard/t-7"]);
        commit.0
    }

    #[test]
    fn a_worktree_where_it_was_recorded_is_located_here() {
        let sandbox = Sandbox::new();
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        let located = sandbox
            .git
            .locate(REPO, TICKET, &worktree, None, &Start::Wip)
            .unwrap();
        assert_eq!(located, Located::Here);
    }

    #[test]
    fn a_worktree_recorded_outside_the_roots_is_rerooted_from_its_pushed_branch() {
        let sandbox = Sandbox::new();
        let commit = pushed_and_lost(&sandbox);
        let located = sandbox
            .git
            .locate(REPO, TICKET, &elsewhere(), None, &Start::Wip)
            .unwrap();
        let Located::Rerooted {
            worktree,
            commit: head,
        } = located
        else {
            panic!("{located:?}")
        };
        assert_eq!(
            worktree.path,
            sandbox.git.worktrees.join("example/widgets/t-7")
        );
        assert_eq!(head.0, commit);
        assert!(worktree.path.join("work").exists());
        assert_eq!(
            sandbox.run(&worktree.path, &["symbolic-ref", "--short", "HEAD"]),
            "yard/t-7"
        );
        // A second call finds the worktree the first one made.
        let again = sandbox
            .git
            .locate(REPO, TICKET, &elsewhere(), None, &Start::Wip)
            .unwrap();
        assert!(matches!(again, Located::Rerooted { .. }), "{again:?}");
        assert_eq!(
            sandbox
                .git
                .locate(REPO, TICKET, &worktree, None, &Start::Wip)
                .unwrap(),
            Located::Here
        );
    }

    #[test]
    fn a_move_from_the_branch_drops_the_local_commits_a_surviving_branch_holds() {
        let sandbox = Sandbox::new();
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        sandbox.git.push(&worktree).unwrap();
        let clone = sandbox.git.clones.join(REPO);
        let pushed = sandbox.run(&clone, &["rev-parse", "refs/heads/yard/t-7"]);
        // A commit never pushed: the local branch keeps it past the removal.
        sandbox.write(&worktree.path, "local", "only here\n");
        sandbox.git.commit(&worktree, "t-7: local").unwrap();
        sandbox.git.remove_worktree(REPO, TICKET).unwrap();
        let located = sandbox
            .git
            .locate(REPO, TICKET, &elsewhere(), None, &Start::Branch)
            .unwrap();
        let Located::Rerooted { commit, worktree } = located else {
            panic!("{located:?}")
        };
        assert_eq!(commit.0, pushed.trim());
        assert!(!worktree.path.join("local").exists());
    }

    #[test]
    fn a_move_to_a_recorded_save_starts_there_not_at_a_newer_wip_ref_or_surviving_commits() {
        let sandbox = Sandbox::new();
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        let wip = "HEAD:refs/yard/wip/yard/t-7";
        sandbox.write(&worktree.path, "one", "job 1\n");
        let first = sandbox.git.commit(&worktree, "t-7: one").unwrap();
        sandbox.run(&worktree.path, &["push", "--quiet", "origin", wip]);
        // Job 2's save reached the remote but the record never saw it.
        sandbox.write(&worktree.path, "two", "job 2\n");
        sandbox.git.commit(&worktree, "t-7: two").unwrap();
        sandbox.run(
            &worktree.path,
            &["push", "--quiet", "--force", "origin", wip],
        );
        sandbox.git.remove_worktree(REPO, TICKET).unwrap();
        // The local branch survives, past the saved commit, as after a stay.
        let clone = sandbox.git.clones.join(REPO);
        let local = sandbox.run(&clone, &["rev-parse", "refs/heads/yard/t-7"]);
        assert_ne!(local.trim(), first.0);

        let located = sandbox
            .git
            .locate(
                REPO,
                TICKET,
                &elsewhere(),
                None,
                &Start::Commit(first.clone()),
            )
            .unwrap();
        let Located::Rerooted { commit, worktree } = located else {
            panic!("{located:?}")
        };
        assert_eq!(commit, first);
        assert!(worktree.path.join("one").exists());
        assert!(!worktree.path.join("two").exists());
        let local = sandbox.run(&clone, &["rev-parse", "refs/heads/yard/t-7"]);
        assert_eq!(local.trim(), first.0);
    }

    #[test]
    fn a_move_that_gave_everything_up_drops_a_surviving_local_branch_when_nothing_is_pushed() {
        let sandbox = Sandbox::new();
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        sandbox.write(&worktree.path, "lost", "never saved\n");
        sandbox.git.commit(&worktree, "t-7: lost").unwrap();
        sandbox.git.remove_worktree(REPO, TICKET).unwrap();
        let clone = sandbox.git.clones.join(REPO);

        let located = sandbox
            .git
            .locate(REPO, TICKET, &elsewhere(), None, &Start::Base)
            .unwrap();
        assert_eq!(located, Located::Missing);
        let local = sandbox.run(&clone, &["branch", "--list", "yard/t-7"]);
        assert!(local.trim().is_empty(), "{local}");
        // The caller's fresh worktree starts from the base.
        let fresh = sandbox.git.worktree(REPO, TICKET).unwrap();
        assert!(!fresh.path.join("lost").exists());
    }

    #[test]
    fn a_fresh_worktree_after_a_move_that_gave_everything_up_ignores_the_wip_ref() {
        let sandbox = Sandbox::new();
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        let base = sandbox.git.current_head(&worktree).unwrap();
        sandbox.write(&worktree.path, "given_up", "saved, but no wip.saved\n");
        sandbox.git.commit(&worktree, "t-7: given up").unwrap();
        // A save that moved the wip ref but was never recorded.
        let wip = "HEAD:refs/yard/wip/yard/t-7";
        sandbox.run(&worktree.path, &["push", "--quiet", "origin", wip]);
        sandbox.write(&worktree.path, "loose", "uncommitted\n");
        sandbox.git.save_wip(&worktree).unwrap();
        sandbox.git.remove_worktree(REPO, TICKET).unwrap();

        let located = sandbox
            .git
            .locate(REPO, TICKET, &elsewhere(), None, &Start::Base)
            .unwrap();
        assert_eq!(located, Located::Missing);
        let fresh = sandbox.git.fresh_worktree(REPO, TICKET).unwrap();
        assert_eq!(sandbox.git.current_head(&fresh).unwrap(), base);
        assert!(!fresh.path.join("given_up").exists());
        assert!(!fresh.path.join("loose").exists());
        assert!(!sandbox.git.changed(&fresh).unwrap());
    }

    #[test]
    fn a_rerooted_worktree_starts_from_the_saved_head_only_when_it_descends_from_the_branch() {
        let sandbox = Sandbox::new();
        // Saved work on top of the pushed branch: the saved head wins.
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        sandbox.git.push(&worktree).unwrap();
        sandbox.write(&worktree.path, "saved", "two\n");
        let saved = sandbox.git.commit(&worktree, "t-7: saved").unwrap();
        let wip = "HEAD:refs/yard/wip/yard/t-7";
        sandbox.run(&worktree.path, &["push", "--quiet", "origin", wip]);
        let clone = sandbox.git.clones.join(REPO);
        let path = worktree.path.to_str().unwrap().to_string();
        sandbox.run(&clone, &["worktree", "remove", "--force", &path]);
        sandbox.run(&clone, &["branch", "-D", "yard/t-7"]);
        let located = sandbox
            .git
            .locate(REPO, TICKET, &elsewhere(), None, &Start::Wip)
            .unwrap();
        let Located::Rerooted { commit, .. } = located else {
            panic!("{located:?}")
        };
        assert_eq!(commit, saved);

        // A move gave the saved work up (`--from-branch`): the pushed
        // branch's head, though the saved head descends from it.
        let pushed = sandbox.run(&clone, &["rev-parse", "refs/remotes/origin/yard/t-7"]);
        sandbox.run(&clone, &["worktree", "remove", "--force", &path]);
        sandbox.run(&clone, &["branch", "-D", "yard/t-7"]);
        let located = sandbox
            .git
            .locate(REPO, TICKET, &elsewhere(), None, &Start::Branch)
            .unwrap();
        let Located::Rerooted { commit, .. } = located else {
            panic!("{located:?}")
        };
        assert_eq!(commit.0, pushed.trim());

        // The branch moved past the saved head on another path: the branch
        // wins, however recent the saved commit.
        let sandbox = Sandbox::new();
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        sandbox.write(&worktree.path, "saved", "two\n");
        sandbox.git.commit(&worktree, "t-7: saved").unwrap();
        sandbox.run(&worktree.path, &["push", "--quiet", "origin", wip]);
        sandbox.run(&worktree.path, &["reset", "--quiet", "--hard", "HEAD^"]);
        sandbox.write(&worktree.path, "pushed", "three\n");
        let pushed = sandbox.git.commit(&worktree, "t-7: pushed").unwrap();
        sandbox.git.push(&worktree).unwrap();
        let clone = sandbox.git.clones.join(REPO);
        let path = worktree.path.to_str().unwrap().to_string();
        sandbox.run(&clone, &["worktree", "remove", "--force", &path]);
        sandbox.run(&clone, &["branch", "-D", "yard/t-7"]);
        let located = sandbox
            .git
            .locate(REPO, TICKET, &elsewhere(), None, &Start::Wip)
            .unwrap();
        let Located::Rerooted { commit, .. } = located else {
            panic!("{located:?}")
        };
        assert_eq!(commit, pushed);
    }

    #[test]
    fn the_branch_work_shows_its_commits_and_new_files() {
        let sandbox = Sandbox::new();
        let (worktree, _) = dirty(&sandbox);
        let text = Git::uncommitted(&sandbox.git, &worktree).unwrap();
        // The commit, the change to a tracked file and the new file's text.
        assert!(text.contains("+one"), "{text}");
        assert!(text.contains("+changed"), "{text}");
        assert!(text.contains("new file untracked:\ntwo"), "{text}");
        assert!(!text.contains("ignored"), "{text}");
        // A clean worktree with a commit is not `Nothing`.
        let clean = sandbox.git.worktree(REPO, TicketId(8)).unwrap();
        sandbox.write(&clean.path, "kept", "kept\n");
        sandbox.git.commit(&clean, "t-8: work").unwrap();
        assert!(
            Git::uncommitted(&sandbox.git, &clean)
                .unwrap()
                .contains("+kept")
        );
    }

    #[test]
    fn a_rerooted_worktree_gets_saved_uncommitted_work_back_as_changes() {
        let sandbox = Sandbox::new();
        let (worktree, commit) = dirty(&sandbox);
        sandbox.git.push(&worktree).unwrap();
        sandbox.git.save_wip(&worktree).unwrap();
        let clone = sandbox.git.clones.join(REPO);
        let path = worktree.path.to_str().unwrap().to_string();
        sandbox.run(&clone, &["worktree", "remove", "--force", &path]);
        sandbox.run(&clone, &["branch", "-D", "yard/t-7"]);
        let located = sandbox
            .git
            .locate(REPO, TICKET, &elsewhere(), None, &Start::Wip)
            .unwrap();
        let Located::Rerooted {
            worktree,
            commit: head,
        } = located
        else {
            panic!("{located:?}")
        };
        // The real head, not the save commit, clean until a job's start
        // lays the save over it.
        assert_eq!(head, commit);
        assert_eq!(sandbox.git.head(&worktree.path).unwrap(), commit);
        assert!(!sandbox.git.changed(&worktree).unwrap());
        let save = sandbox.git.restore_saved(&worktree).unwrap();
        assert!(save.is_some());
        assert_eq!(sandbox.git.head(&worktree.path).unwrap(), commit);
        let mut paths = sandbox.git.uncommitted(&worktree.path).unwrap();
        paths.sort();
        assert_eq!(paths, ["README", "staged", "untracked"]);
        assert_eq!(
            fs::read_to_string(worktree.path.join("untracked")).unwrap(),
            "two\n"
        );
        assert!(!super::restoring(&worktree.path).exists());
    }

    #[test]
    fn a_rerooted_worktree_with_saved_work_lets_the_merge_of_main_pass() {
        let sandbox = Sandbox::new();
        let (worktree, _) = dirty(&sandbox);
        sandbox.git.push(&worktree).unwrap();
        sandbox.git.save_wip(&worktree).unwrap();
        let clone = sandbox.git.clones.join(REPO);
        let path = worktree.path.to_str().unwrap().to_string();
        sandbox.run(&clone, &["worktree", "remove", "--force", &path]);
        sandbox.run(&clone, &["branch", "-D", "yard/t-7"]);
        // Main moves a file the saved work also changed.
        sandbox.push_to_main("other", "README", "from main\n");
        // The reroot of a pass whose next step is yardd's, as at `wait_ci`.
        let located = sandbox
            .git
            .locate(REPO, TICKET, &elsewhere(), None, &Start::Wip)
            .unwrap();
        let Located::Rerooted { worktree, .. } = located else {
            panic!("{located:?}")
        };
        let merged = sandbox.git.merge_main(&worktree);
        assert!(matches!(merged, Ok(MergeMain::Merged(_))), "{merged:?}");
    }

    #[test]
    fn a_job_after_the_merge_of_main_gets_the_saved_work_back_on_the_merged_head() {
        let sandbox = Sandbox::new();
        let (worktree, _) = dirty(&sandbox);
        sandbox.git.push(&worktree).unwrap();
        sandbox.git.save_wip(&worktree).unwrap();
        let clone = sandbox.git.clones.join(REPO);
        let path = worktree.path.to_str().unwrap().to_string();
        sandbox.run(&clone, &["worktree", "remove", "--force", &path]);
        sandbox.run(&clone, &["branch", "-D", "yard/t-7"]);
        sandbox.push_to_main("other", "upstream", "upstream\n");
        let located = sandbox
            .git
            .locate(REPO, TICKET, &elsewhere(), None, &Start::Wip)
            .unwrap();
        let Located::Rerooted { worktree, .. } = located else {
            panic!("{located:?}")
        };
        let MergeMain::Merged(merged) = sandbox.git.merge_main(&worktree).unwrap() else {
            panic!("main did not merge")
        };
        // The job's start: the save goes over the merged head as changes,
        // once.
        assert!(sandbox.git.restore_saved(&worktree).unwrap().is_some());
        assert_eq!(sandbox.git.head(&worktree.path).unwrap(), merged);
        let mut paths = sandbox.git.uncommitted(&worktree.path).unwrap();
        paths.sort();
        assert_eq!(paths, ["README", "staged", "untracked"]);
        assert_eq!(
            fs::read_to_string(worktree.path.join("README")).unwrap(),
            "changed\n"
        );
        assert_eq!(
            fs::read_to_string(worktree.path.join("upstream")).unwrap(),
            "upstream\n"
        );
        assert_eq!(sandbox.git.restore_saved(&worktree).unwrap(), None);
    }

    /// The worktree `dirty` made, saved and lost, rerooted from its save.
    fn rerooted_from_a_save(sandbox: &Sandbox) -> (Worktree, CommitSha) {
        let (worktree, commit) = dirty(sandbox);
        sandbox.git.push(&worktree).unwrap();
        sandbox.git.save_wip(&worktree).unwrap();
        let clone = sandbox.git.clones.join(REPO);
        let path = worktree.path.to_str().unwrap().to_string();
        sandbox.run(&clone, &["worktree", "remove", "--force", &path]);
        sandbox.run(&clone, &["branch", "-D", "yard/t-7"]);
        (worktree, commit)
    }

    fn locate_wip(sandbox: &Sandbox) -> Worktree {
        let located = sandbox
            .git
            .locate(REPO, TICKET, &elsewhere(), None, &Start::Wip)
            .unwrap();
        let Located::Rerooted { worktree, .. } = located else {
            panic!("{located:?}")
        };
        worktree
    }

    #[test]
    fn a_save_conflicting_with_a_merged_head_is_laid_over_as_conflict_markers() {
        let sandbox = Sandbox::new();
        rerooted_from_a_save(&sandbox);
        // Main changes the file the save also changes; the branch's own
        // commits leave it alone, so the merge of main is clean.
        sandbox.push_to_main("other", "README", "from main\n");
        let worktree = locate_wip(&sandbox);
        let MergeMain::Merged(merged) = sandbox.git.merge_main(&worktree).unwrap() else {
            panic!("main did not merge")
        };
        assert!(sandbox.git.restore_saved(&worktree).unwrap().is_some());
        assert_eq!(sandbox.git.head(&worktree.path).unwrap(), merged);
        let readme = fs::read_to_string(worktree.path.join("README")).unwrap();
        assert!(readme.contains("<<<<<<<"), "{readme}");
        assert!(readme.contains("from main"), "{readme}");
        assert!(readme.contains("changed"), "{readme}");
        // The rest of the save came over whole, and it is consumed.
        assert_eq!(
            fs::read_to_string(worktree.path.join("untracked")).unwrap(),
            "two\n"
        );
        assert_eq!(sandbox.git.restore_saved(&worktree).unwrap(), None);
    }

    #[test]
    fn a_merge_repair_with_a_kept_save_keeps_its_merge_and_gets_the_save_after_it() {
        let sandbox = Sandbox::new();
        rerooted_from_a_save(&sandbox);
        // Main changes a file the branch's own commit made: the merge of
        // main conflicts and is left in progress for a repair job.
        sandbox.push_to_main("other", "committed", "from main\n");
        let worktree = locate_wip(&sandbox);
        let MergeMain::Conflict { paths, .. } = sandbox.git.merge_main(&worktree).unwrap() else {
            panic!("main merged")
        };
        assert_eq!(paths, ["committed"]);
        // The repair job's start: nothing is laid over the unresolved merge,
        // and its markers are as the merge left them.
        let before = fs::read_to_string(worktree.path.join("committed")).unwrap();
        assert!(sandbox.git.restore_saved(&worktree).unwrap().is_none());
        assert_eq!(
            fs::read_to_string(worktree.path.join("committed")).unwrap(),
            before
        );
        assert!(before.contains("<<<<<<<"), "{before}");
        assert!(!worktree.path.join("untracked").exists());
        // The merge resolved and committed, the next job gets the save.
        sandbox.write(&worktree.path, "committed", "resolved\n");
        sandbox.run(&worktree.path, &["add", "committed"]);
        sandbox.run(&worktree.path, &["commit", "--quiet", "--no-edit"]);
        assert!(sandbox.git.restore_saved(&worktree).unwrap().is_some());
        assert_eq!(
            fs::read_to_string(worktree.path.join("untracked")).unwrap(),
            "two\n"
        );
        assert_eq!(
            fs::read_to_string(worktree.path.join("committed")).unwrap(),
            "resolved\n"
        );
    }

    #[test]
    fn a_reroot_that_stopped_before_it_was_in_place_is_made_again_with_its_save() {
        let sandbox = Sandbox::new();
        rerooted_from_a_save(&sandbox);
        let worktree = locate_wip(&sandbox);
        // The process stopped with the worktree made beside its path and not
        // yet moved: the real path is not usable, the staging one is.
        let clone = sandbox.git.clones.join(REPO);
        let staging = super::restoring(&worktree.path);
        sandbox.run(
            &clone,
            &[
                "worktree",
                "move",
                worktree.path.to_str().unwrap(),
                staging.to_str().unwrap(),
            ],
        );
        assert!(!worktree.path.exists());
        let again = locate_wip(&sandbox);
        assert_eq!(again.path, worktree.path);
        assert!(!sandbox.git.changed(&again).unwrap());
        assert!(sandbox.git.restore_saved(&again).unwrap().is_some());
        assert_eq!(
            fs::read_to_string(again.path.join("untracked")).unwrap(),
            "two\n"
        );
        assert!(!staging.exists());
    }

    #[test]
    fn a_reroot_that_stopped_inside_worktree_add_never_leaves_its_path_usable_without_its_save() {
        let sandbox = Sandbox::new();
        rerooted_from_a_save(&sandbox);
        // `worktree add` makes the worktree, then its `post-checkout` hook
        // fails: the process stopped after the add, before the note of the
        // save was written.
        let clone = sandbox.git.clones.join(REPO);
        let hook = clone.join(".git/hooks/post-checkout");
        fs::write(&hook, "#!/bin/sh\nexit 1\n").unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
        let located = sandbox
            .git
            .locate(REPO, TICKET, &elsewhere(), None, &Start::Wip);
        assert!(located.is_err(), "{located:?}");
        let path = sandbox
            .git
            .located(&super::repo_path(REPO).unwrap(), TICKET)
            .path;
        assert!(!path.exists());
        // The next call makes it again, and the save is still its own.
        fs::remove_file(&hook).unwrap();
        let again = locate_wip(&sandbox);
        assert_eq!(again.path, path);
        assert!(sandbox.git.restore_saved(&again).unwrap().is_some());
        assert_eq!(
            fs::read_to_string(again.path.join("untracked")).unwrap(),
            "two\n"
        );
    }

    #[test]
    fn a_save_kept_across_a_clean_merge_of_main_is_laid_over_after_the_next_move() {
        let sandbox = Sandbox::new();
        rerooted_from_a_save(&sandbox);
        sandbox.push_to_main("other", "upstream", "upstream\n");
        let worktree = locate_wip(&sandbox);
        let MergeMain::Merged(merged) = sandbox.git.merge_main(&worktree).unwrap() else {
            panic!("main did not merge")
        };
        sandbox.git.push(&worktree).unwrap();
        // The ticket moves again before a job, and the pushed head is no
        // descendant of the save.
        let clone = sandbox.git.clones.join(REPO);
        let path = worktree.path.to_str().unwrap().to_string();
        sandbox.run(&clone, &["worktree", "remove", "--force", &path]);
        sandbox.run(&clone, &["branch", "-D", "yard/t-7"]);
        let again = locate_wip(&sandbox);
        assert_eq!(sandbox.git.head(&again.path).unwrap(), merged);
        assert!(!sandbox.git.changed(&again).unwrap());
        assert!(sandbox.git.restore_saved(&again).unwrap().is_some());
        assert_eq!(
            fs::read_to_string(again.path.join("untracked")).unwrap(),
            "two\n"
        );
        assert_eq!(
            fs::read_to_string(again.path.join("upstream")).unwrap(),
            "upstream\n"
        );
    }

    #[test]
    fn a_save_after_a_stopped_repair_still_holds_the_save_its_merge_deferred() {
        let sandbox = Sandbox::new();
        rerooted_from_a_save(&sandbox);
        sandbox.push_to_main("other", "committed", "from main\n");
        let worktree = locate_wip(&sandbox);
        let MergeMain::Conflict { .. } = sandbox.git.merge_main(&worktree).unwrap() else {
            panic!("main merged")
        };
        assert!(sandbox.git.restore_saved(&worktree).unwrap().is_none());
        // The repair job stops with its merge unresolved, and its worktree
        // is saved over the ref that holds the first save.
        let saved = sandbox.git.save_wip(&worktree).unwrap();
        let clone = sandbox.git.clones.join(REPO);
        let files = sandbox.run(&clone, &["ls-tree", "-r", "--name-only", &saved.0]);
        let files: Vec<&str> = files.lines().collect();
        assert!(files.contains(&"untracked"), "{files:?}");
        assert!(files.contains(&"staged"), "{files:?}");
        assert!(sandbox.git.is_save(&clone, &saved.0).unwrap());
        // The save is still kept for the job after the merge.
        assert!(sandbox.git.pending_save(&worktree.path).unwrap().is_some());
    }

    #[test]
    fn a_kept_save_that_cannot_be_read_is_an_error_not_no_save() {
        let sandbox = Sandbox::new();
        rerooted_from_a_save(&sandbox);
        let worktree = locate_wip(&sandbox);
        let kept = sandbox.git.kept_save(&worktree.path).unwrap();
        fs::remove_file(&kept).unwrap();
        fs::create_dir(&kept).unwrap();
        assert!(sandbox.git.restore_saved(&worktree).is_err());
        assert!(sandbox.git.save_wip(&worktree).is_err());
    }

    #[test]
    fn a_restore_stopped_after_the_index_reset_is_finished_by_the_next_one() {
        let sandbox = Sandbox::new();
        rerooted_from_a_save(&sandbox);
        let worktree = locate_wip(&sandbox);
        let kept = sandbox.git.kept_save(&worktree.path).unwrap();
        let note = fs::read_to_string(&kept).unwrap();
        assert!(sandbox.git.restore_saved(&worktree).unwrap().is_some());
        // The stop: the files are laid and the index is reset, and the note
        // of the save is still there.
        fs::write(&kept, note).unwrap();
        assert!(sandbox.git.restore_saved(&worktree).unwrap().is_some());
        assert!(!kept.exists());
        let mut paths = sandbox.git.uncommitted(&worktree.path).unwrap();
        paths.sort();
        assert_eq!(paths, ["README", "staged", "untracked"]);
        assert_eq!(
            fs::read_to_string(worktree.path.join("README")).unwrap(),
            "changed\n"
        );
        assert_eq!(sandbox.git.restore_saved(&worktree).unwrap(), None);
    }

    #[test]
    fn a_save_that_conflicts_in_a_binary_file_keeps_its_bytes_beside_main() {
        let sandbox = Sandbox::new();
        sandbox.push_to_main("first", "bin", "\0base");
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        assert!(worktree.path.join("bin").exists());
        sandbox.write(&worktree.path, "committed", "one\n");
        sandbox.git.commit(&worktree, "t-7: work").unwrap();
        sandbox.git.push(&worktree).unwrap();
        sandbox.write(&worktree.path, "bin", "\0save");
        sandbox.git.save_wip(&worktree).unwrap();
        let clone = sandbox.git.clones.join(REPO);
        let path = worktree.path.to_str().unwrap().to_string();
        sandbox.run(&clone, &["worktree", "remove", "--force", &path]);
        sandbox.run(&clone, &["branch", "-D", "yard/t-7"]);
        sandbox.push_to_main("second", "bin", "\0main");
        let worktree = locate_wip(&sandbox);
        let MergeMain::Merged(_) = sandbox.git.merge_main(&worktree).unwrap() else {
            panic!("main did not merge")
        };
        assert!(sandbox.git.restore_saved(&worktree).unwrap().is_some());
        assert_eq!(fs::read(worktree.path.join("bin")).unwrap(), b"\0main");
        assert_eq!(
            fs::read(worktree.path.join("bin.yard-saved")).unwrap(),
            b"\0save"
        );
    }

    #[test]
    fn a_worktree_with_no_kept_save_restores_nothing() {
        let sandbox = Sandbox::new();
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        assert_eq!(sandbox.git.restore_saved(&worktree).unwrap(), None);
        assert!(!sandbox.git.changed(&worktree).unwrap());
    }

    #[test]
    fn a_save_the_pushed_head_does_not_hold_is_unused() {
        let sandbox = Sandbox::new();
        assert_eq!(sandbox.git.unused_save(REPO, TICKET, None).unwrap(), None);
        let (worktree, commit) = dirty(&sandbox);
        sandbox.git.push(&worktree).unwrap();
        sandbox.git.save_wip(&worktree).unwrap();
        let unused = sandbox
            .git
            .unused_save(REPO, TICKET, Some(&commit))
            .unwrap();
        let Some(save) = unused else {
            panic!("no unused save")
        };
        assert_ne!(save, commit);
        assert_eq!(
            sandbox.git.unused_save(REPO, TICKET, None).unwrap(),
            Some(save.clone())
        );
        // A head that holds the save used it.
        assert_eq!(
            sandbox.git.unused_save(REPO, TICKET, Some(&save)).unwrap(),
            None
        );
    }

    #[test]
    fn a_worktree_still_at_an_old_root_of_the_same_clone_is_rerooted_not_refused() {
        let sandbox = Sandbox::new();
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        sandbox.write(&worktree.path, "work", "one\n");
        let commit = sandbox.git.commit(&worktree, "t-7: work").unwrap();
        sandbox.git.push(&worktree).unwrap();
        // The worktree stays registered and on disk, at a root this runner
        // no longer has.
        let clone = sandbox.git.clones.join(REPO);
        let old = sandbox.root.join("old-root/t-7");
        fs::create_dir_all(old.parent().unwrap()).unwrap();
        let from = worktree.path.to_str().unwrap().to_string();
        sandbox.run(&clone, &["worktree", "move", &from, old.to_str().unwrap()]);
        let recorded = Worktree {
            path: old.clone(),
            branch: "yard/t-7".to_string(),
        };
        let located = sandbox
            .git
            .locate(REPO, TICKET, &recorded, None, &Start::Wip)
            .unwrap();
        let Located::Rerooted {
            worktree,
            commit: head,
        } = located
        else {
            panic!("{located:?}")
        };
        assert_eq!(head, commit);
        assert_eq!(
            worktree.path,
            sandbox.git.worktrees.join("example/widgets/t-7")
        );
        assert!(worktree.path.join("work").exists());
        assert!(old.exists());
    }

    #[test]
    fn a_worktree_recorded_elsewhere_with_nothing_pushed_is_missing() {
        let sandbox = Sandbox::new();
        let located = sandbox
            .git
            .locate(REPO, TICKET, &elsewhere(), None, &Start::Wip)
            .unwrap();
        assert_eq!(located, Located::Missing);
        assert!(!sandbox.git.worktrees.join("example/widgets/t-7").exists());
    }

    #[test]
    fn the_state_is_the_head_and_the_uncommitted_paths_and_none_without_a_worktree() {
        let sandbox = Sandbox::new();
        assert_eq!(sandbox.git.state(REPO, TICKET).unwrap(), None);
        let (_, commit) = dirty(&sandbox);
        let state = sandbox.git.state(REPO, TICKET).unwrap().unwrap();
        assert_eq!(state.head, commit);
        let mut paths = state.uncommitted;
        paths.sort();
        assert_eq!(paths, ["README", "staged", "untracked"]);
    }

    #[test]
    fn a_closed_tickets_work_is_saved_to_its_ref_without_moving_anything() {
        let sandbox = Sandbox::new();
        assert_eq!(sandbox.git.save_closed(REPO, TICKET).unwrap(), None);
        let (worktree, commit) = dirty(&sandbox);
        let index =
            |sandbox: &Sandbox| sandbox.run(&worktree.path, &["diff", "--cached", "--name-only"]);
        let before = (
            index(&sandbox),
            sandbox.run(&worktree.path, &["status", "--porcelain"]),
        );
        let saved = sandbox.git.save_closed(REPO, TICKET).unwrap().unwrap();
        let remote = sandbox.root.join("remote.git");
        assert_eq!(
            sandbox.run(&remote, &["rev-parse", "refs/yard/closed/t-7"]),
            saved.0
        );
        // On top of the head; the branch, the index and the files stay.
        assert_eq!(
            sandbox.run(&remote, &["rev-parse", "refs/yard/closed/t-7^"]),
            commit.0
        );
        assert_eq!(sandbox.git.current_head(&worktree).unwrap(), commit);
        let after = (
            index(&sandbox),
            sandbox.run(&worktree.path, &["status", "--porcelain"]),
        );
        assert_eq!(after, before);
        // Each file comes back from the ref; the ignored one is left out.
        let show =
            |path: &str| sandbox.run(&remote, &["show", &format!("refs/yard/closed/t-7:{path}")]);
        assert_eq!(show("committed"), "one");
        assert_eq!(show("untracked"), "two");
        assert_eq!(show("README"), "changed");
        assert_eq!(show("staged"), "three");
        let ignored = sandbox
            .git
            .run(
                &remote,
                &["cat-file", "-e", "refs/yard/closed/t-7:target/build"],
            )
            .unwrap();
        assert!(!ignored.success);
        // A second close replaces it; then the ref is deleted, twice.
        sandbox.write(&worktree.path, "untracked", "four\n");
        let again = sandbox.git.save_closed(REPO, TICKET).unwrap().unwrap();
        assert_eq!(
            sandbox.run(&remote, &["rev-parse", "refs/yard/closed/t-7"]),
            again.0
        );
        sandbox.git.delete_closed(REPO, TICKET).unwrap();
        sandbox.git.delete_closed(REPO, TICKET).unwrap();
        let gone = sandbox
            .git
            .run(
                &remote,
                &["rev-parse", "--verify", "--quiet", "refs/yard/closed/t-7"],
            )
            .unwrap();
        assert!(!gone.success);
    }

    /// `yard park bundle` (parks.md section 3b): a bundle of one ref at the
    /// park's commit, which no remote ref holds, that a clone of the repo
    /// fetches: the held head, and the commit a close would save, its
    /// untracked files and its new workflow included.
    #[test]
    fn a_parks_commit_is_bundled_with_one_ref_for_a_clone_to_fetch() {
        let sandbox = Sandbox::new();
        let (worktree, commit) = dirty(&sandbox);
        sandbox.write(&worktree.path, ".github/workflows/ci.yml", "on: push\n");
        let taker = sandbox.checkout("taker");
        let file = sandbox.root.join("park.bundle");
        let fetched = |commit: &CommitSha| {
            let bytes = sandbox.git.bundle_commit(REPO, TICKET, commit).unwrap();
            fs::write(&file, bytes).unwrap();
            let heads = sandbox.run(&taker, &["bundle", "list-heads", file.to_str().unwrap()]);
            assert_eq!(heads, format!("{} refs/yard/bundle/t-7", commit.0));
            let file = file.to_str().unwrap();
            sandbox.run(&taker, &["fetch", "--quiet", file, "refs/yard/bundle/t-7"]);
            sandbox.run(&taker, &["rev-parse", "FETCH_HEAD"])
        };

        // The held head: committed, pushed nowhere.
        let remote = sandbox.root.join("remote.git");
        let held = sandbox
            .git
            .run(&remote, &["cat-file", "-e", &commit.0])
            .unwrap();
        assert!(!held.success);
        assert_eq!(fetched(&commit), commit.0);

        // The close's commit: the compare sees the new workflow, and the
        // bundle carries the untracked files.
        let closed = sandbox.git.closed_workflows(REPO, TICKET).unwrap().unwrap();
        let workflow = closed
            .files
            .iter()
            .find(|file| file.path == ".github/workflows/ci.yml")
            .unwrap();
        assert_eq!(workflow.head.as_deref(), Some("on: push\n"));
        assert_eq!(
            (workflow.remote.as_deref(), workflow.base.as_deref()),
            (None, None)
        );
        assert_eq!(fetched(&closed.commit), closed.commit.0);
        let show = |path: &str| sandbox.run(&taker, &["show", &format!("FETCH_HEAD:{path}")]);
        assert_eq!(show("untracked"), "two");
        assert_eq!(show(".github/workflows/ci.yml"), "on: push");
        // Nothing moved in the worktree, and no ref was left behind.
        assert_eq!(sandbox.git.current_head(&worktree).unwrap(), commit);
        let left = sandbox.run(&worktree.path, &["for-each-ref", "refs/yard/bundle/"]);
        assert_eq!(left, "");

        // A commit the worktree does not hold is refused.
        let unknown = CommitSha("0123456789abcdef0123456789abcdef01234567".to_string());
        let error = sandbox
            .git
            .bundle_commit(REPO, TICKET, &unknown)
            .unwrap_err();
        assert!(message(error).contains("does not hold"));
    }

    /// Two requests for one ticket share the bundle file in the git dir: the
    /// clone's lock is held through the read and the removal, so each gets
    /// its own commit's bundle whole.
    #[test]
    fn concurrent_bundle_requests_for_one_ticket_each_get_a_whole_bundle() {
        let sandbox = Sandbox::new();
        let (_worktree, commit) = dirty(&sandbox);
        let closed = sandbox.git.closed_workflows(REPO, TICKET).unwrap().unwrap();
        let commits = [commit, closed.commit];
        let taker = sandbox.checkout("taker");
        let results: Vec<(usize, Vec<u8>)> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..16)
                .map(|n| {
                    let git = &sandbox.git;
                    let commit = &commits[n % 2];
                    scope.spawn(move || (n, git.bundle_commit(REPO, TICKET, commit).unwrap()))
                })
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        for (n, bytes) in results {
            let file = sandbox.root.join(format!("concurrent-{n}.bundle"));
            fs::write(&file, bytes).unwrap();
            let heads = sandbox.run(&taker, &["bundle", "list-heads", file.to_str().unwrap()]);
            assert_eq!(heads, format!("{} refs/yard/bundle/t-7", commits[n % 2].0));
        }
    }

    #[test]
    fn a_save_whose_push_fails_errs_and_leaves_the_worktree_as_it_was() {
        let sandbox = Sandbox::new();
        let (worktree, commit) = dirty(&sandbox);
        let hook = sandbox.root.join("remote.git/hooks/pre-receive");
        fs::write(&hook, "#!/bin/sh\necho refused by the test >&2\nexit 1\n").unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
        let before = sandbox.run(&worktree.path, &["status", "--porcelain"]);
        let error = message(sandbox.git.save_closed(REPO, TICKET).unwrap_err());
        assert!(error.contains("refused by the test"), "{error}");
        assert_eq!(
            sandbox.run(&worktree.path, &["status", "--porcelain"]),
            before
        );
        assert_eq!(sandbox.git.current_head(&worktree).unwrap(), commit);
        assert!(worktree.path.join("untracked").exists());
    }

    #[test]
    fn push_sends_the_branch_and_returns_its_head() {
        let sandbox = Sandbox::new();
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        sandbox.write(&worktree.path, "work", "one\n");
        let commit = sandbox.git.commit(&worktree, "t-7: work").unwrap();
        assert_eq!(sandbox.git.push(&worktree).unwrap(), commit);
        assert_eq!(sandbox.remote_head("yard/t-7"), commit.0);
    }

    #[test]
    fn push_sends_the_named_commit_not_whatever_the_branch_has_become() {
        let sandbox = Sandbox::new();
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        sandbox.write(&worktree.path, "work", "one\n");
        let first = sandbox.git.commit(&worktree, "t-7: one").unwrap();
        sandbox.write(&worktree.path, "work", "two\n");
        sandbox.git.commit(&worktree, "t-7: two").unwrap();
        sandbox.git.push_commit(&worktree, &first).unwrap();
        assert_eq!(sandbox.remote_head("yard/t-7"), first.0);
    }

    #[test]
    fn a_rejected_push_fails_with_stderr_and_never_forces() {
        let sandbox = Sandbox::new();
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        // Someone else puts a commit on the branch first.
        let other = sandbox.checkout("other");
        sandbox.run(&other, &["switch", "--quiet", "-c", "yard/t-7"]);
        sandbox.write(&other, "theirs", "theirs\n");
        sandbox.run(&other, &["add", "theirs"]);
        sandbox.run(&other, &["commit", "--quiet", "-m", "theirs"]);
        sandbox.run(&other, &["push", "--quiet", "origin", "yard/t-7"]);
        let theirs = sandbox.remote_head("yard/t-7");

        sandbox.write(&worktree.path, "mine", "mine\n");
        sandbox.git.commit(&worktree, "t-7: mine").unwrap();
        let error = message(sandbox.git.push(&worktree).unwrap_err());
        assert!(error.contains("git push"), "{error}");
        assert!(error.contains("rejected"), "{error}");
        assert_eq!(sandbox.remote_head("yard/t-7"), theirs);
    }

    #[test]
    fn merge_main_is_up_to_date_when_main_has_not_moved() {
        let sandbox = Sandbox::new();
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        assert_eq!(
            sandbox.git.merge_main(&worktree).unwrap(),
            MergeMain::UpToDate
        );
    }

    #[test]
    fn merge_main_merges_without_rebasing() {
        let sandbox = Sandbox::new();
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        sandbox.write(&worktree.path, "work", "one\n");
        let mine = sandbox.git.commit(&worktree, "t-7: work").unwrap();
        sandbox.push_to_main("other", "upstream", "upstream\n");

        let MergeMain::Merged(merged) = sandbox.git.merge_main(&worktree).unwrap() else {
            panic!("expected a merge");
        };
        let path = &worktree.path;
        assert_eq!(sandbox.git.head(path).unwrap(), merged);
        let parents = sandbox.run(path, &["rev-list", "--parents", "-n", "1", "HEAD"]);
        let main = sandbox.remote_head("main");
        assert_eq!(parents, format!("{} {} {main}", merged.0, mine.0));
        assert!(path.join("upstream").exists());
    }

    #[test]
    fn a_merge_of_main_by_hand_is_a_main_merge_and_a_plain_commit_is_not() {
        let sandbox = Sandbox::new();
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        let path = &worktree.path;
        sandbox.write(path, "work", "one\n");
        let mine = sandbox.git.commit(&worktree, "t-7: work").unwrap();
        sandbox.push_to_main("other", "upstream", "upstream\n");
        sandbox.run(path, &["fetch", "--quiet", "origin", "main"]);
        sandbox.run(path, &["merge", "--quiet", "--no-edit", "origin/main"]);
        let merged = sandbox.git.head(path).unwrap();

        let git = &sandbox.git;
        assert!(git.is_main_merge(&worktree, &merged, &mine).unwrap());
        // Onto another commit than its first parent: not this branch's merge.
        let base = CommitSha(sandbox.run(path, &["rev-parse", "HEAD^2^"]));
        assert!(!git.is_main_merge(&worktree, &merged, &base).unwrap());

        sandbox.write(path, "work", "two\n");
        let by_hand = git.commit(&worktree, "by hand").unwrap();
        assert!(!git.is_main_merge(&worktree, &by_hand, &merged).unwrap());

        // A merge by hand of a branch that is not main is not a main merge.
        sandbox.run(path, &["switch", "--quiet", "-c", "side", mine.0.as_str()]);
        sandbox.write(path, "side", "side\n");
        let side = git.commit(&worktree, "side").unwrap();
        sandbox.run(path, &["switch", "--quiet", "yard/t-7"]);
        sandbox.run(path, &["merge", "--quiet", "--no-edit", side.0.as_str()]);
        let side_merge = git.head(path).unwrap();
        assert!(!git.is_main_merge(&worktree, &side_merge, &by_hand).unwrap());
    }

    #[test]
    fn a_merge_git_makes_is_reproduced_and_one_changed_by_hand_is_not() {
        let sandbox = Sandbox::new();
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        let path = &worktree.path;
        sandbox.write(path, "work", "one\n");
        let mine = sandbox.git.commit(&worktree, "t-7: work").unwrap();
        sandbox.push_to_main("other", "upstream", "upstream\n");
        let MergeMain::Merged(merged) = sandbox.git.merge_main(&worktree).unwrap() else {
            panic!("expected a merge");
        };
        let git = &sandbox.git;
        assert!(git.reproduces_merge(&worktree, &merged).unwrap());
        // A plain commit is no merge.
        assert!(!git.reproduces_merge(&worktree, &mine).unwrap());

        // The same merge with a file changed before its commit, as a
        // conflict resolved by hand leaves it.
        sandbox.run(path, &["reset", "--quiet", "--hard", mine.0.as_str()]);
        sandbox.run(path, &["merge", "--quiet", "--no-commit", "origin/main"]);
        sandbox.write(path, "work", "by hand\n");
        sandbox.run(path, &["add", "work"]);
        sandbox.run(path, &["commit", "--quiet", "--no-edit"]);
        let by_hand = git.head(path).unwrap();
        assert_eq!(git.parents(&worktree, &by_hand).unwrap().len(), 2);
        assert!(!git.reproduces_merge(&worktree, &by_hand).unwrap());
    }

    mod follow_up;
    mod renumber;

    #[test]
    fn a_clean_merge_of_main_has_no_resolution() {
        let sandbox = Sandbox::new();
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        sandbox.write(&worktree.path, "work", "one\n");
        let mine = sandbox.git.commit(&worktree, "t-7: work").unwrap();
        sandbox.push_to_main("other", "upstream", "upstream\n");
        let MergeMain::Merged(merged) = sandbox.git.merge_main(&worktree).unwrap() else {
            panic!("expected a merge");
        };
        let git = &sandbox.git;
        let parents = git.parents(&worktree, &merged).unwrap();
        let tree = git.merge_tree(&worktree, &parents[0], &parents[1]).unwrap();
        assert!(tree.conflicted.is_empty());
        let own = sandbox.run(&worktree.path, &["rev-parse", "HEAD^{tree}"]);
        assert_eq!(tree.tree, own);
        assert_eq!(git.resolution(&worktree, &merged).unwrap(), None);
        // A commit with one parent is no merge to review.
        assert_eq!(git.resolution(&worktree, &mine).unwrap(), None);
    }

    /// A branch and main that both rewrote `file` from `base`, merged with the
    /// conflict resolved as `resolved` and `also` written into the branch's
    /// own `work` file before the commit, when given.
    fn conflict_resolved(resolved: &str, also: Option<&str>) -> (Sandbox, Worktree, CommitSha) {
        let sandbox = Sandbox::new();
        sandbox.push_to_main("base", "file", "base\n");
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        sandbox.write(&worktree.path, "work", "one\n");
        sandbox.write(&worktree.path, "file", "mine\n");
        sandbox.git.commit(&worktree, "t-7: work").unwrap();
        sandbox.push_to_main("other", "file", "theirs\n");
        let MergeMain::Conflict { paths, .. } = sandbox.git.merge_main(&worktree).unwrap() else {
            panic!("expected a conflict");
        };
        assert_eq!(paths, ["file"]);
        // The worktree is the merge in progress, as the merge-repair job finds it.
        sandbox.write(&worktree.path, "file", resolved);
        if let Some(also) = also {
            sandbox.write(&worktree.path, "work", also);
        }
        // `commit` sees no change when the resolution is the branch's own
        // version: commit the merge as the job would.
        sandbox.run(&worktree.path, &["add", "--all"]);
        sandbox.run(&worktree.path, &["commit", "--quiet", "--no-edit"]);
        let merge = sandbox.git.head(&worktree.path).unwrap();
        (sandbox, worktree, merge)
    }

    #[test]
    fn a_resolved_conflict_names_its_file_and_the_base_branch_commits_that_touched_it() {
        let (sandbox, worktree, merge) = conflict_resolved("mine\ntheirs\n", None);
        let git = &sandbox.git;
        let parents = git.parents(&worktree, &merge).unwrap();
        assert_eq!(parents.len(), 2);
        let tree = git.merge_tree(&worktree, &parents[0], &parents[1]).unwrap();
        assert_eq!(tree.conflicted, ["file"]);
        let resolution = git.resolution(&worktree, &merge).unwrap().unwrap();
        assert_eq!(resolution.conflicted, ["file"]);
        assert_eq!(resolution.differs, ["file"]);
        assert_eq!(
            resolution.subjects,
            [("file".to_string(), vec!["main moves".to_string()])]
        );
        // Only the files the resolution names are in its diff.
        assert!(resolution.diff.contains("+mine"), "{}", resolution.diff);
        assert!(!resolution.diff.contains("work"), "{}", resolution.diff);
    }

    #[test]
    fn a_hand_edit_to_a_file_that_did_not_conflict_is_in_the_resolution_diff() {
        let (sandbox, worktree, merge) = conflict_resolved("mine\ntheirs\n", Some("by hand\n"));
        let resolution = sandbox.git.resolution(&worktree, &merge).unwrap().unwrap();
        assert_eq!(resolution.conflicted, ["file"]);
        assert_eq!(resolution.differs, ["file", "work"]);
        assert!(resolution.diff.contains("+by hand"), "{}", resolution.diff);

        // A clean merge with only the edit: still not git's own merge.
        let sandbox = Sandbox::new();
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        let path = &worktree.path;
        sandbox.write(path, "work", "one\n");
        sandbox.git.commit(&worktree, "t-7: work").unwrap();
        sandbox.push_to_main("other", "upstream", "upstream\n");
        sandbox.run(path, &["fetch", "--quiet", "origin", "main"]);
        sandbox.run(path, &["merge", "--quiet", "--no-commit", "origin/main"]);
        sandbox.write(path, "work", "by hand\n");
        let merge = sandbox.git.commit(&worktree, "t-7: merge main").unwrap();
        let resolution = sandbox.git.resolution(&worktree, &merge).unwrap().unwrap();
        assert!(resolution.conflicted.is_empty());
        assert_eq!(resolution.differs, ["work"]);
        assert!(resolution.diff.contains("-one"), "{}", resolution.diff);
        assert!(resolution.diff.contains("+by hand"), "{}", resolution.diff);
        assert!(!resolution.diff.contains("upstream"), "{}", resolution.diff);
    }

    /// `file` at `base` on main, rewritten as `mine` on the branch and as
    /// `theirs` on main by a commit with `subject`, then merged with the
    /// conflict resolved as `resolved`, and `extra` files written into the
    /// merge commit as they are.
    fn resolved_as(
        base: &[u8],
        mine: &[u8],
        theirs: &[u8],
        subject: &str,
        resolved: &[u8],
        extra: &[(&str, &str)],
    ) -> Resolution {
        resolved_in(
            "file",
            &[],
            base,
            mine,
            &[theirs],
            &[subject],
            resolved,
            extra,
        )
    }

    /// [`resolved_as`] for the file `name`, with `config` set in the repo
    /// and one commit on main per entry of `theirs`, each with the subject
    /// at the same place in `subjects`.
    #[allow(clippy::too_many_arguments)]
    fn resolved_in(
        name: &str,
        config: &[(&str, &str)],
        base: &[u8],
        mine: &[u8],
        theirs: &[&[u8]],
        subjects: &[&str],
        resolved: &[u8],
        extra: &[(&str, &str)],
    ) -> Resolution {
        let sandbox = Sandbox::new();
        let seed = sandbox.checkout("base");
        fs::write(seed.join(name), base).unwrap();
        sandbox.write(&seed, "work", "one\n");
        sandbox.run(&seed, &["add", "--all"]);
        sandbox.run(&seed, &["commit", "--quiet", "-m", "base"]);
        sandbox.run(&seed, &["push", "--quiet", "origin", "main"]);
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        for (key, value) in config {
            sandbox.run(&worktree.path, &["config", key, value]);
        }
        fs::write(worktree.path.join(name), mine).unwrap();
        sandbox.git.commit(&worktree, "t-7: work").unwrap();
        let other = sandbox.checkout("other");
        for (text, subject) in theirs.iter().zip(subjects) {
            fs::write(other.join(name), text).unwrap();
            sandbox.run(&other, &["commit", "--quiet", "-am", subject]);
        }
        sandbox.run(&other, &["push", "--quiet", "origin", "main"]);
        let MergeMain::Conflict { .. } = sandbox.git.merge_main(&worktree).unwrap() else {
            panic!("expected a conflict");
        };
        fs::write(worktree.path.join(name), resolved).unwrap();
        for (file, text) in extra {
            sandbox.write(&worktree.path, file, text);
        }
        sandbox.run(&worktree.path, &["add", "--all"]);
        sandbox.run(&worktree.path, &["commit", "--quiet", "--no-edit"]);
        let merge = sandbox.git.head(&worktree.path).unwrap();
        sandbox.git.resolution(&worktree, &merge).unwrap().unwrap()
    }

    fn lines(prefix: &str, count: usize) -> String {
        (0..count).map(|n| format!("{prefix} {n}\n")).collect()
    }

    fn counts(resolution: &Resolution) -> Vec<(String, bool, u32, u32)> {
        resolution
            .remerged
            .iter()
            .map(|file| (file.path.clone(), file.conflicted, file.added, file.removed))
            .collect()
    }

    #[test]
    fn keeping_both_sides_of_a_long_conflict_adds_and_removes_nothing_but_markers() {
        let (mine, theirs) = (lines("mine", 300), lines("theirs", 300));
        let both = format!("{mine}{theirs}");
        let resolution = resolved_as(
            b"base\n",
            mine.as_bytes(),
            theirs.as_bytes(),
            "main moves",
            both.as_bytes(),
            &[],
        );
        assert_eq!(counts(&resolution), [("file".to_string(), true, 0, 0)]);
        assert!(resolution.binary.is_empty());
        assert!(resolution.undone.is_empty(), "{:?}", resolution.undone);
    }

    #[test]
    fn a_resolution_that_writes_or_drops_lines_counts_them_and_an_edit_elsewhere_shows_unconflicted()
     {
        let (mine, theirs) = (lines("mine", 5), lines("theirs", 101));
        let more = format!("{mine}{theirs}{}", lines("new", 101));
        let resolution = resolved_as(
            b"base\n",
            mine.as_bytes(),
            theirs.as_bytes(),
            "main moves",
            more.as_bytes(),
            &[],
        );
        assert_eq!(counts(&resolution), [("file".to_string(), true, 101, 0)]);

        let resolution = resolved_as(
            b"base\n",
            mine.as_bytes(),
            theirs.as_bytes(),
            "main moves",
            mine.as_bytes(),
            &[],
        );
        assert_eq!(counts(&resolution), [("file".to_string(), true, 0, 101)]);

        let both = format!("{mine}{theirs}");
        let extra = [("work", "by hand\n")];
        let resolution = resolved_as(
            b"base\n",
            mine.as_bytes(),
            theirs.as_bytes(),
            "main moves",
            both.as_bytes(),
            &extra,
        );
        assert_eq!(
            counts(&resolution),
            [
                ("file".to_string(), true, 0, 0),
                ("work".to_string(), false, 1, 1)
            ]
        );
    }

    #[test]
    fn a_conflicted_file_with_a_quoted_name_is_measured_by_its_own_path() {
        let (mine, theirs) = (lines("mine", 5), lines("theirs", 5));
        let more = format!("{mine}{theirs}{}", lines("new", 101));
        let resolution = resolved_in(
            "caf\u{e9}.rs",
            &[],
            b"base\n",
            mine.as_bytes(),
            &[theirs.as_bytes()],
            &["main moves"],
            more.as_bytes(),
            &[],
        );
        assert_eq!(resolution.conflicted, ["caf\u{e9}.rs"]);
        assert_eq!(
            counts(&resolution),
            [("caf\u{e9}.rs".to_string(), true, 101, 0)]
        );
    }

    #[test]
    fn header_paths_are_unquoted() {
        assert_eq!(
            header_path("\"a/caf\\303\\251.rs\" \"b/caf\\303\\251.rs\"").as_deref(),
            Some("caf\u{e9}.rs")
        );
        assert_eq!(
            header_path("\"a/a\\tb\\\"c\" \"b/a\\tb\\\"c\"").as_deref(),
            Some("a\tb\"c")
        );
        assert_eq!(header_path("a/x y b/x y").as_deref(), Some("x y"));
    }

    #[test]
    fn lines_that_look_like_markers_outside_a_conflict_region_are_counted() {
        // 101 separator lines the resolution drops from the file's own text.
        let rule = "=========\n".repeat(100) + "======= note\n";
        let (mine, theirs) = (format!("{rule}mine\n"), "theirs\n".to_string());
        let resolution = resolved_as(
            format!("{rule}base\n").as_bytes(),
            mine.as_bytes(),
            theirs.as_bytes(),
            "main moves",
            b"mine\n",
            &[],
        );
        // The 101 rule lines and main's `theirs`.
        assert_eq!(counts(&resolution), [("file".to_string(), true, 0, 102)]);
    }

    #[test]
    fn seven_equals_lines_inside_a_conflict_region_are_counted_but_the_separator() {
        // 101 Markdown rules the branch wrote in the conflicted lines, which
        // the resolution drops: only the one real separator is a marker.
        let mine = "=======\n".repeat(101) + "mine\n";
        let resolution = resolved_as(
            b"base\n",
            mine.as_bytes(),
            b"theirs\n",
            "main moves",
            b"mine\n",
            &[],
        );
        // The 101 rules and main's `theirs`.
        assert_eq!(counts(&resolution), [("file".to_string(), true, 0, 102)]);
    }

    #[test]
    fn removed_lines_of_seven_pipes_are_the_files_own_and_counted() {
        // 101 `|||||||` content lines the branch wrote, which the resolution
        // drops, whatever conflict style the user set.
        let mine = "|||||||\n".repeat(101) + "mine\n";
        for style in ["merge", "diff3", "zdiff3"] {
            let resolution = resolved_in(
                "file",
                &[("merge.conflictStyle", style)],
                b"base\n",
                mine.as_bytes(),
                &[b"theirs\n"],
                &["main moves"],
                b"mine\n",
                &[],
            );
            // The 101 pipe lines and main's `theirs`.
            assert_eq!(
                counts(&resolution),
                [("file".to_string(), true, 0, 102)],
                "{style}"
            );
        }
    }

    #[test]
    fn one_dropped_pipe_line_is_a_changed_line_for_an_always_full_file() {
        // `merge_always_full` fires on `added + removed > 0` in the file.
        let resolution = resolved_in(
            "file",
            &[],
            b"base\n",
            b"|||||||\nmine\n",
            &[b"theirs\n"],
            &["main moves"],
            b"mine\ntheirs\n",
            &[],
        );
        assert_eq!(counts(&resolution), [("file".to_string(), true, 0, 1)]);
    }

    #[test]
    fn a_bare_opening_marker_line_dropped_after_a_resolved_conflict_is_counted() {
        // Git labels every marker it writes, so a bare `<<<<<<<` is the
        // file's own: it opens no region, and dropping it is a changed line
        // (`merge_always_full` fires on `added + removed > 0`).
        let context = lines("context", 9);
        let base = format!("base\n{context}<<<<<<<\n");
        let mine = format!("mine\n{context}<<<<<<<\n");
        let theirs = format!("theirs\n{context}<<<<<<<\n");
        let resolved = format!("mine\ntheirs\n{context}");
        let resolution = resolved_in(
            "file",
            &[],
            base.as_bytes(),
            mine.as_bytes(),
            &[theirs.as_bytes()],
            &["main moves"],
            resolved.as_bytes(),
            &[],
        );
        assert_eq!(counts(&resolution), [("file".to_string(), true, 0, 1)]);
    }

    #[test]
    fn a_user_zdiff3_style_does_not_change_the_count() {
        let (base, mine, theirs) = (lines("base", 50), lines("mine", 50), lines("theirs", 50));
        let both = format!("{mine}{theirs}");
        let resolution = resolved_in(
            "file",
            &[("merge.conflictStyle", "zdiff3")],
            base.as_bytes(),
            mine.as_bytes(),
            &[theirs.as_bytes()],
            &["main moves"],
            both.as_bytes(),
            &[],
        );
        assert_eq!(counts(&resolution), [("file".to_string(), true, 0, 0)]);
    }

    #[test]
    fn the_diff3_base_section_is_not_a_dropped_line() {
        let (base, mine, theirs) = (lines("base", 50), lines("mine", 50), lines("theirs", 50));
        let both = format!("{mine}{theirs}");
        let resolution = resolved_in(
            "file",
            &[("merge.conflictStyle", "diff3")],
            base.as_bytes(),
            mine.as_bytes(),
            &[theirs.as_bytes()],
            &["main moves"],
            both.as_bytes(),
            &[],
        );
        assert_eq!(counts(&resolution), [("file".to_string(), true, 0, 0)]);
    }

    #[test]
    fn a_dropped_or_restored_blank_line_is_undone() {
        let resolution = resolved_as(
            b"a\nb\nc\n",
            b"a\nB\nc\n",
            b"a\n\nc\n",
            "main writes a blank",
            b"a\nB\nc\n",
            &[],
        );
        assert_eq!(
            resolution.undone,
            [undone("file", false, Some("main writes a blank"), "")]
        );
        let resolution = resolved_as(
            b"a\n\nc\nd\n",
            b"a\n\nC\nd\n",
            b"a\nT\nc\nd\n",
            "main drops the blank",
            b"a\n\nC\nT\nd\n",
            &[],
        );
        assert!(
            resolution
                .undone
                .contains(&undone("file", true, Some("main drops the blank"), "")),
            "{:?}",
            resolution.undone
        );
    }

    #[test]
    fn a_restored_line_names_the_commit_that_deleted_it_not_the_last_to_change_its_count() {
        // Main deletes the first `x`, then the second; the resolution brings
        // back only the first.
        let resolution = resolved_in(
            "file",
            &[],
            b"a\nx\nb\nx\nc\n",
            b"a\nX\nb\nx\nc\n",
            &[b"a\nb\nx\nc\n", b"a\nb\nc\n"],
            &["main drops the first x", "main drops the second x"],
            b"a\nx\nb\nc\n",
            &[],
        );
        assert!(
            resolution
                .undone
                .contains(&undone("file", true, Some("main drops the first x"), "x")),
            "{:?}",
            resolution.undone
        );
    }

    #[test]
    fn a_binary_conflicted_file_is_named_binary() {
        let resolution = resolved_as(
            b"\0base",
            b"\0mine",
            b"\0theirs",
            "main moves",
            b"\0mine",
            &[],
        );
        assert_eq!(resolution.binary, ["file"]);
        assert!(resolution.undone.is_empty());
    }

    fn undone(file: &str, restored: bool, main: Option<&str>, line: &str) -> Undone {
        Undone {
            file: file.to_string(),
            restored,
            main: main.map(str::to_string),
            line: line.to_string(),
        }
    }

    #[test]
    fn a_resolution_that_drops_a_line_main_added_names_the_main_commit() {
        let resolution = resolved_as(
            b"a\nb\nc\n",
            b"a\nB\nc\n",
            b"a\nT\nc\n",
            "main writes T",
            b"a\nB\nc\n",
            &[],
        );
        assert_eq!(
            resolution.undone,
            [undone("file", false, Some("main writes T"), "T")]
        );
    }

    #[test]
    fn a_resolution_that_restores_a_line_main_deleted_names_the_main_commit() {
        let resolution = resolved_as(
            b"a\nb\nc\nd\n",
            b"a\nB\nc\nd\n",
            b"a\nT\nc\n",
            "main drops d",
            b"a\nB\nT\nc\nd\n",
            &[],
        );
        assert_eq!(
            resolution.undone,
            [undone("file", true, Some("main drops d"), "d")]
        );
    }

    #[test]
    fn a_resolution_that_drops_a_line_the_ticket_added_names_the_branch() {
        let resolution = resolved_as(
            b"a\nb\nc\n",
            b"a\nB\nc\n",
            b"a\nT\nc\n",
            "main writes T",
            b"a\nT\nc\n",
            &[],
        );
        assert_eq!(resolution.undone, [undone("file", false, None, "B")]);
    }

    #[test]
    fn a_conflict_resolved_as_one_parents_version_shows_against_the_other() {
        // This branch's version kept: main's change is dropped.
        let (sandbox, worktree, merge) = conflict_resolved("mine\n", None);
        let resolution = sandbox.git.resolution(&worktree, &merge).unwrap().unwrap();
        assert_eq!(resolution.conflicted, ["file"]);
        let (_, against_base) = resolution
            .diff
            .split_once("against the base branch")
            .unwrap();
        assert!(against_base.contains("-theirs"), "{}", resolution.diff);
        assert!(against_base.contains("+mine"), "{}", resolution.diff);
    }

    #[test]
    fn a_fast_forward_to_main_is_a_main_merge() {
        let sandbox = Sandbox::new();
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        let onto = sandbox.git.head(&worktree.path).unwrap();
        sandbox.push_to_main("other", "upstream", "upstream\n");
        let MergeMain::Merged(forward) = sandbox.git.merge_main(&worktree).unwrap() else {
            panic!("expected a fast-forward");
        };
        assert_eq!(forward.0, sandbox.remote_head("main"));
        assert!(
            sandbox
                .git
                .is_main_merge(&worktree, &forward, &onto)
                .unwrap()
        );
        // Main's head is no merge onto itself.
        assert!(
            !sandbox
                .git
                .is_main_merge(&worktree, &forward, &forward)
                .unwrap()
        );
    }

    #[test]
    fn ahead_of_main_is_false_on_a_fresh_branch_and_true_after_a_commit() {
        let sandbox = Sandbox::new();
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        assert!(!sandbox.git.ahead_of_main(&worktree).unwrap());

        sandbox.write(&worktree.path, "work", "one\n");
        sandbox.git.commit(&worktree, "t-7: work").unwrap();
        assert!(sandbox.git.ahead_of_main(&worktree).unwrap());
    }

    #[test]
    fn is_ancestor_fetches_a_commit_someone_else_pushed_and_answers_both_ways() {
        let sandbox = Sandbox::new();
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        sandbox.write(&worktree.path, "work", "one\n");
        let pushed = sandbox.git.commit(&worktree, "t-7: work").unwrap();
        sandbox.git.push(&worktree).unwrap();

        // Someone else adds a commit to the branch. This worktree does not
        // have it until the ancestry check fetches the branch.
        let other = sandbox.checkout("other");
        sandbox.run(&other, &["switch", "--quiet", "yard/t-7"]);
        sandbox.write(&other, "theirs", "theirs\n");
        sandbox.run(&other, &["add", "theirs"]);
        sandbox.run(&other, &["commit", "--quiet", "-m", "theirs"]);
        sandbox.run(&other, &["push", "--quiet", "origin", "yard/t-7"]);
        let theirs = CommitSha(sandbox.remote_head("yard/t-7"));

        assert!(
            !sandbox
                .git
                .is_ancestor(&worktree, &theirs, &pushed)
                .unwrap()
        );
        assert!(
            sandbox
                .git
                .is_ancestor(&worktree, &pushed, &theirs)
                .unwrap()
        );
        // The base of the branch is in the history of what was pushed.
        let base = CommitSha(sandbox.remote_head("main"));
        assert!(sandbox.git.is_ancestor(&worktree, &base, &pushed).unwrap());
        // A commit git does not know is a failure to answer, not a no.
        let unknown = CommitSha("0".repeat(40));
        assert!(
            sandbox
                .git
                .is_ancestor(&worktree, &unknown, &pushed)
                .is_err()
        );
    }

    /// The ancestry check's fetch writes the shared `origin/<branch>` ref, so
    /// it waits for the clone lock like every other writer of the clone.
    #[test]
    fn is_ancestor_waits_for_the_clone_lock_while_another_lane_holds_it() {
        let sandbox = Sandbox::new();
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        sandbox.write(&worktree.path, "work", "one\n");
        let pushed = sandbox.git.commit(&worktree, "t-7: work").unwrap();
        sandbox.git.push(&worktree).unwrap();

        let held = sandbox.git.lock_clone(Path::new(REPO)).unwrap();
        std::thread::scope(|scope| {
            let check = scope.spawn(|| sandbox.git.is_ancestor(&worktree, &pushed, &pushed));
            std::thread::sleep(Duration::from_millis(300));
            assert!(
                !check.is_finished(),
                "the ancestry check fetched while the clone lock was held"
            );
            drop(held);
            assert!(check.join().unwrap().unwrap());
        });
    }

    #[test]
    fn a_conflict_names_the_paths_and_main_and_is_left_in_progress_until_aborted() {
        let sandbox = Sandbox::new();
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        sandbox.write(&worktree.path, "README", "mine\n");
        let mine = sandbox.git.commit(&worktree, "t-7: work").unwrap();
        sandbox.push_to_main("other", "README", "theirs\n");

        let MergeMain::Conflict { main, paths } = sandbox.git.merge_main(&worktree).unwrap() else {
            panic!("expected a conflict");
        };
        assert_eq!(paths, ["README"]);
        let path = &worktree.path;
        assert_eq!(sandbox.run(path, &["rev-parse", "MERGE_HEAD"]), main.0);
        assert!(sandbox.git.changed(&worktree).unwrap());

        sandbox.git.abort_merge(&worktree).unwrap();
        sandbox.git.abort_merge(&worktree).unwrap();
        assert_eq!(sandbox.git.head(path).unwrap(), mine);
        assert_eq!(sandbox.run(path, &["status", "--porcelain"]), "");
        assert_eq!(fs::read_to_string(path.join("README")).unwrap(), "mine\n");
    }

    #[test]
    fn a_merge_committed_with_markers_is_seen_and_reset_drops_it() {
        let sandbox = Sandbox::new();
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        sandbox.write(&worktree.path, "README", "mine\n");
        let mine = sandbox.git.commit(&worktree, "t-7: work").unwrap();
        sandbox.push_to_main("other", "README", "theirs\n");
        let MergeMain::Conflict { main, paths } = sandbox.git.merge_main(&worktree).unwrap() else {
            panic!("expected a conflict");
        };
        let merged = sandbox.git.commit(&worktree, "t-7: merge main").unwrap();
        assert_eq!(
            sandbox.git.parents(&worktree, &merged).unwrap(),
            [mine.clone(), main]
        );
        assert_eq!(
            sandbox.git.conflict_markers(&worktree, &paths).unwrap(),
            ["README"]
        );

        sandbox.git.reset(&worktree, &mine).unwrap();
        assert_eq!(sandbox.git.head(&worktree.path).unwrap(), mine);
        assert_eq!(sandbox.git.parents(&worktree, &mine).unwrap().len(), 1);
        assert!(
            sandbox
                .git
                .conflict_markers(&worktree, &paths)
                .unwrap()
                .is_empty()
        );
    }

    /// A merge of main into a branch that both rewrote `file` from `base`, committed with
    /// `resolved` as the file's content: the conflicted paths and the markers
    /// `conflict_markers` sees in them.
    fn merged_with(
        file: &str,
        base: &str,
        mine: &str,
        theirs: &str,
        resolved: &str,
    ) -> (Vec<String>, Vec<String>) {
        let sandbox = Sandbox::new();
        sandbox.push_to_main("base", file, base);
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        sandbox.write(&worktree.path, file, mine);
        sandbox.git.commit(&worktree, "t-7: work").unwrap();
        sandbox.push_to_main("other", file, theirs);
        let MergeMain::Conflict { paths, .. } = sandbox.git.merge_main(&worktree).unwrap() else {
            panic!("expected a conflict");
        };
        sandbox.write(&worktree.path, file, resolved);
        sandbox.git.commit(&worktree, "t-7: merge main").unwrap();
        let markers = sandbox.git.conflict_markers(&worktree, &paths).unwrap();
        (paths, markers)
    }

    #[test]
    fn a_conflicted_path_git_would_quote_is_named_and_searched_as_stored() {
        let file = "src/caf\u{e9}.rs";
        let (paths, markers) =
            merged_with(file, "base\n", "mine\n", "theirs\n", "<<<<<<< HEAD\nmine\n");
        assert_eq!(paths, [file]);
        assert_eq!(markers, [file]);
    }

    #[test]
    fn a_leftover_separator_is_a_marker_but_one_both_parents_hold_is_not() {
        let (_, markers) = merged_with(
            "notes.md",
            "base\n",
            "mine\n",
            "theirs\n",
            "mine\n=======\ntheirs\n",
        );
        assert_eq!(markers, ["notes.md"]);
        let title = "Title\n=======\nbase\n";
        let (_, markers) = merged_with(
            "notes.md",
            title,
            "Title\n=======\nmine\n",
            "Title\n=======\ntheirs\n",
            "Title\n=======\nmine\ntheirs\n",
        );
        assert!(markers.is_empty(), "{markers:?}");
        // A separator both parents took from the base does not hide a
        // leftover one.
        let (_, markers) = merged_with(
            "notes.md",
            title,
            "Title\n=======\nmine\n",
            "Title\n=======\ntheirs\n",
            "Title\n=======\nmine\n=======\ntheirs\n",
        );
        assert_eq!(markers, ["notes.md"]);
    }

    /// Each side adds its own Markdown heading: a merge that keeps both keeps
    /// both underlines, which is no leftover separator.
    /// Each side rewrites the base's heading. Keeping both is the same text
    /// as the conflict with only its outer marker lines removed, so it is
    /// taken for a leftover separator and parks.
    #[test]
    fn keeping_both_rewrites_of_a_base_heading_cannot_be_told_from_a_leftover_and_parks() {
        let kept_both = "Mine\n=======\nTheirs\n=======\nx\n";
        let (_, markers) = merged_with(
            "notes.md",
            "Title\n=======\nx\n",
            "Mine\n=======\nx\n",
            "Theirs\n=======\nx\n",
            kept_both,
        );
        assert_eq!(markers, ["notes.md"]);
    }

    #[test]
    fn a_merge_keeping_a_heading_from_each_side_has_no_marker() {
        let (_, markers) = merged_with(
            "notes.md",
            "base\n",
            "Mine\n=======\nbase\n",
            "Theirs\n=======\nbase\n",
            "Mine\n=======\nTheirs\n=======\nbase\n",
        );
        assert!(markers.is_empty(), "{markers:?}");
        let (_, markers) = merged_with(
            "notes.md",
            "base\n",
            "Mine\n=======\nbase\n",
            "Theirs\n=======\nbase\n",
            "Mine\n=======\n=======\nTheirs\n=======\nbase\n",
        );
        assert_eq!(markers, ["notes.md"]);
    }

    #[test]
    fn a_hook_child_holding_the_output_does_not_hold_the_call() {
        use std::os::unix::fs::PermissionsExt;
        use std::time::Instant;

        let sandbox = Sandbox::new();
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        let hooks = sandbox.run(&worktree.path, &["rev-parse", "--git-path", "hooks"]);
        let hook = worktree.path.join(hooks).join("pre-commit");
        fs::create_dir_all(hook.parent().unwrap()).unwrap();
        // The background sleep inherits git's stdout and stderr, and runs far
        // past the limit below: a call that waits for it cannot pass.
        fs::write(&hook, "#!/bin/sh\nsleep 120 &\n").unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
        sandbox.write(&worktree.path, "work", "one\n");

        let start = Instant::now();
        sandbox.git.commit(&worktree, "t-7: work").unwrap();
        // Generous enough for a loaded host; a wait on the child takes 120 s.
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "{:?}",
            start.elapsed()
        );
    }

    #[test]
    fn removing_a_worktree_deletes_it_and_its_build_output_and_keeps_the_branch() {
        let sandbox = Sandbox::new();
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        sandbox.write(&worktree.path, ".gitignore", "target/\n");
        let commit = sandbox.git.commit(&worktree, "t-7: work").unwrap();
        fs::create_dir(worktree.path.join("target")).unwrap();
        sandbox.write(&worktree.path, "target/out", "built\n");
        sandbox.write(&worktree.path, "scratch", "untracked\n");

        assert_eq!(sandbox.git.remove_worktree(REPO, TICKET).unwrap(), worktree);
        assert!(!worktree.path.exists());
        let clone = sandbox.git.clones.join(REPO);
        assert_eq!(sandbox.run(&clone, &["rev-parse", "yard/t-7"]), commit.0);
        // Gone already: a second removal succeeds, and the ticket can start again.
        sandbox.git.remove_worktree(REPO, TICKET).unwrap();
        // One that was never made is removed with success too.
        sandbox.git.remove_worktree(REPO, TicketId(8)).unwrap();
        assert_eq!(sandbox.git.worktree(REPO, TICKET).unwrap(), worktree);
    }

    #[test]
    fn deleting_the_remote_branch_removes_it_and_one_already_gone_is_success() {
        let sandbox = Sandbox::new();
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        sandbox.write(&worktree.path, "work", "done\n");
        sandbox.git.commit(&worktree, "t-7: work").unwrap();
        sandbox.git.push(&worktree).unwrap();
        let remote = sandbox.root.join("remote.git");
        assert_eq!(
            sandbox.run(&remote, &["branch", "--list", "yard/t-7"]),
            "yard/t-7"
        );

        assert_eq!(
            sandbox.git.delete_branch(REPO, TICKET, None).unwrap(),
            "yard/t-7"
        );
        assert_eq!(sandbox.run(&remote, &["branch", "--list", "yard/t-7"]), "");
        // Deleted already: the second call succeeds, as does one never pushed.
        sandbox.git.delete_branch(REPO, TICKET, None).unwrap();
        assert_eq!(
            sandbox.git.delete_branch(REPO, TicketId(8), None).unwrap(),
            "yard/t-8"
        );
    }

    #[test]
    fn an_imported_branch_is_deleted_though_no_worktree_was_ever_made() {
        let sandbox = Sandbox::new();
        let other = sandbox.checkout("other");
        sandbox.run(&other, &["checkout", "--quiet", "-b", "fix/thing"]);
        sandbox.write(&other, "old", "work\n");
        sandbox.run(&other, &["add", "old"]);
        sandbox.run(&other, &["commit", "--quiet", "-m", "old work"]);
        sandbox.run(&other, &["push", "--quiet", "origin", "fix/thing"]);
        let remote = sandbox.root.join("remote.git");
        assert_eq!(
            sandbox.run(&remote, &["branch", "--list", "fix/thing"]),
            "fix/thing"
        );

        let deleted = sandbox
            .git
            .delete_branch(REPO, TICKET, Some("fix/thing"))
            .unwrap();

        assert_eq!(deleted, "fix/thing");
        assert_eq!(sandbox.run(&remote, &["branch", "--list", "fix/thing"]), "");
    }

    #[test]
    fn a_branch_another_actor_deletes_between_the_look_and_the_push_is_still_deleted() {
        let sandbox = Sandbox::new();
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        sandbox.write(&worktree.path, "work", "done\n");
        sandbox.git.commit(&worktree, "t-7: work").unwrap();
        sandbox.git.push(&worktree).unwrap();
        // The remote deletes the branch as the push arrives, then refuses it.
        let remote = sandbox.root.join("remote.git");
        let hook = remote.join("hooks").join("pre-receive");
        fs::write(
            &hook,
            "#!/bin/sh\ngit update-ref -d refs/heads/yard/t-7\nexit 1\n",
        )
        .unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();

        assert_eq!(
            sandbox.git.delete_branch(REPO, TICKET, None).unwrap(),
            "yard/t-7"
        );
        assert_eq!(sandbox.run(&remote, &["branch", "--list", "yard/t-7"]), "");
    }

    #[test]
    fn a_worktree_git_cannot_remove_while_registered_is_an_error_and_survives() {
        let sandbox = Sandbox::new();
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        // A broken `.git` file: git refuses to remove it, yet still lists it.
        sandbox.write(&worktree.path, ".git", "not a gitdir\n");

        let error = message(sandbox.git.remove_worktree(REPO, TICKET).unwrap_err());

        assert!(error.contains("worktree remove"), "{error}");
        assert!(worktree.path.join("README").exists());
    }

    #[test]
    fn an_unregistered_leftover_directory_is_removed() {
        let sandbox = Sandbox::new();
        let path = sandbox.git.worktrees.join(REPO).join(TICKET.to_string());
        fs::create_dir_all(&path).unwrap();
        sandbox.write(&path, "scratch", "left behind\n");

        sandbox.git.remove_worktree(REPO, TICKET).unwrap();

        assert!(!path.exists());
    }

    #[test]
    fn a_command_past_its_timeout_is_killed() {
        let mut sandbox = Sandbox::new();
        sandbox.git.timeout = Duration::ZERO;
        let error = message(sandbox.git.worktree(REPO, TICKET).unwrap_err());
        assert!(error.contains("timed out"), "{error}");
    }

    /// Two lanes in one clone, each with its own adapter as two passes
    /// have: while main moves, each fetches, adds and removes its worktree
    /// and pushes its branch, at the same moments. Git refuses a second
    /// writer to a shared ref, so without the clone lock these fail with
    /// `cannot lock ref`.
    #[test]
    fn two_lanes_write_one_clone_at_once() {
        let sandbox = Sandbox::new();
        let mover = sandbox.checkout("mover");
        let lanes = [TicketId(1), TicketId(2)];
        let barrier = std::sync::Barrier::new(lanes.len());
        for round in 0..8 {
            sandbox.write(&mover, "README", &format!("round {round}\n"));
            sandbox.run(&mover, &["commit", "--quiet", "-am", "main moves"]);
            sandbox.run(&mover, &["push", "--quiet", "origin", "main"]);
            std::thread::scope(|scope| {
                let mut lanes_failed = Vec::new();
                for ticket in lanes {
                    let barrier = &barrier;
                    let git = LiveGit::new(&sandbox.git.clones, &sandbox.git.worktrees);
                    // Each step waits for the other lane even after a
                    // failure, so a failure ends the test instead of hanging it.
                    lanes_failed.push(scope.spawn(move || {
                        let mut failed = Vec::new();
                        barrier.wait();
                        let worktree = git.worktree(REPO, ticket);
                        barrier.wait();
                        if let Ok(worktree) = &worktree {
                            failed.extend(git.merge_main(worktree).err());
                        }
                        barrier.wait();
                        if let Ok(worktree) = &worktree {
                            failed.extend(git.push(worktree).err());
                        }
                        barrier.wait();
                        failed.extend(worktree.err());
                        failed.extend(git.remove_worktree(REPO, ticket).err());
                        failed
                    }));
                }
                for lane in lanes_failed {
                    let failed = lane.join().unwrap();
                    assert!(failed.is_empty(), "round {round}: {failed:?}");
                }
            });
        }
    }

    #[test]
    fn has_line_finds_a_trimmed_line_of_a_file_at_the_commit_only() {
        let sandbox = Sandbox::new();
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        sandbox.write(
            &worktree.path,
            "src/a.rs",
            "fn f() {\n    let n = s.split(',');\n}\n",
        );
        let first = sandbox.git.commit(&worktree, "t-7: split").unwrap();
        sandbox.write(
            &worktree.path,
            "src/a.rs",
            "fn f() {\n    let n = parse(s);\n}\n",
        );
        let second = sandbox.git.commit(&worktree, "t-7: parse").unwrap();
        let has = |commit: &CommitSha, path: &str, line: &str| {
            sandbox.git.has_line(&worktree, commit, path, line).unwrap()
        };
        // Compared after trimming whitespace at both ends.
        assert!(has(&first, "src/a.rs", "let n = s.split(',');  "));
        assert!(has(&first, "./src//a.rs", "\tlet n = s.split(',');"));
        // The fix replaced the line: the commit it verified no longer holds it.
        assert!(!has(&second, "src/a.rs", "let n = s.split(',');"));
        assert!(has(&second, "src/a.rs", "let n = parse(s);"));
        // Part of a line, an empty quote, a missing file and a directory hold none.
        assert!(!has(&second, "src/a.rs", "parse(s)"));
        assert!(!has(&second, "src/a.rs", "  "));
        assert!(!has(&second, "src/gone.rs", "let n = parse(s);"));
        assert!(!has(&second, "src", "let n = parse(s);"));
        // A path with `..` is not the file it normalizes to.
        assert!(!has(&second, "src/../src/a.rs", "let n = parse(s);"));
        assert!(!has(&second, "src/b/../a.rs", "let n = parse(s);"));
        // A commit the worktree cannot read is an error, not a missing line.
        let unknown = CommitSha("0".repeat(40));
        assert!(
            sandbox
                .git
                .has_line(&worktree, &unknown, "src/a.rs", "x")
                .is_err()
        );
    }

    /// D-506-1: main holds a citation when the file is at `origin/<main>`
    /// and holds every quote anywhere in its text; the branch's own copy
    /// does not count.
    #[test]
    fn main_holds_reads_the_file_at_main_not_the_branch() {
        let sandbox = Sandbox::new();
        sandbox.push_to_main("other", "src/a.rs", "fn f() {\n    let n = parse(s);\n}\n");
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        sandbox.write(
            &worktree.path,
            "src/a.rs",
            "fn f() {\n    let n = s.split(',');\n}\n",
        );
        sandbox.write(&worktree.path, "src/b.rs", "branch only\n");
        sandbox.git.commit(&worktree, "t-7: split").unwrap();
        let holds = |path: &str, quotes: &[&str]| {
            let quotes: Vec<String> = quotes.iter().map(|q| q.to_string()).collect();
            sandbox.git.main_holds(&worktree, path, &quotes).unwrap()
        };
        assert!(holds("src/a.rs", &[]));
        assert!(holds("src/a.rs", &[" parse(s) ", "fn f()"]));
        assert!(!holds("src/a.rs", &["s.split(',')"]));
        assert!(!holds("src/a.rs", &["parse(s)", "s.split(',')"]));
        assert!(!holds("src/b.rs", &[]));
        assert!(!holds("src", &[]));
    }

    /// D-506-1: main is read as it is when asked, not as the lane last
    /// fetched it: code main removed since, or a file it added since, is
    /// judged on what main has now.
    #[test]
    fn main_holds_reads_main_as_it_is_now() {
        let sandbox = Sandbox::new();
        sandbox.push_to_main("first", "src/a.rs", "fn f() {\n    let n = parse(s);\n}\n");
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        // Main moves after the lane was made: a line goes, a file arrives.
        sandbox.push_to_main("second", "src/a.rs", "fn f() {\n    let n = read(s);\n}\n");
        sandbox.push_to_main("third", "src/new.rs", "fn g() {}\n");
        let holds = |path: &str, quotes: &[&str]| {
            let quotes: Vec<String> = quotes.iter().map(|q| q.to_string()).collect();
            sandbox.git.main_holds(&worktree, path, &quotes).unwrap()
        };
        assert!(!holds("src/a.rs", &["parse(s)"]));
        assert!(holds("src/a.rs", &["read(s)"]));
        assert!(holds("src/new.rs", &["fn g()"]));
    }

    #[test]
    fn on_main_keeps_only_the_paths_main_has_whatever_the_branch_holds() {
        let sandbox = Sandbox::new();
        sandbox.push_to_main("other", "docs/workflow.md", "rules\n");
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        // A file only the branch has is not at the base head.
        sandbox.write(&worktree.path, "AGENTS.md", "branch only\n");
        sandbox.git.commit(&worktree, "t-7: add a doc").unwrap();

        let paths = ["AGENTS.md", "docs/workflow.md", "docs/gone.md"].map(str::to_string);
        assert_eq!(
            sandbox.git.on_main(&worktree, &paths).unwrap(),
            ["docs/workflow.md"]
        );
        assert!(sandbox.git.on_main(&worktree, &[]).unwrap().is_empty());
    }

    /// A file pushed to main after the clone last fetched is found: the
    /// read fetches first. A file only on a lane's branch, a directory and
    /// a missing path are not.
    #[test]
    fn exists_on_base_fetches_and_finds_only_files_on_main() {
        let sandbox = Sandbox::new();
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        sandbox.write(&worktree.path, "docs/branch.md", "branch only\n");
        sandbox.git.commit(&worktree, "t-7: add a doc").unwrap();
        sandbox.git.push(&worktree).unwrap();
        sandbox.push_to_main("other", "docs/units.md", "seconds\n");

        let on_base = |path: &str| sandbox.git.exists_on_base(REPO, path).unwrap();
        assert!(on_base("docs/units.md"));
        assert!(!on_base("docs/branch.md"));
        assert!(!on_base("docs"));
        assert!(!on_base("docs/gone.md"));
    }

    /// Git names `docs/units.md` however the caller spells it, and a symlink
    /// is no document even though git lists it as a blob.
    #[test]
    fn exists_on_base_takes_any_spelling_of_a_path_and_refuses_a_symlink() {
        let sandbox = Sandbox::new();
        sandbox.push_to_main("other", "docs/units.md", "seconds\n");
        let other = sandbox.checkout("linker");
        std::os::unix::fs::symlink("gone.md", other.join("docs-link.md")).unwrap();
        sandbox.run(&other, &["add", "docs-link.md"]);
        sandbox.run(&other, &["commit", "--quiet", "-m", "dangling link"]);
        sandbox.run(&other, &["push", "--quiet", "origin", "main"]);

        let on_base = |path: &str| sandbox.git.exists_on_base(REPO, path).unwrap();
        assert!(on_base("./docs/units.md"));
        assert!(on_base("docs//units.md"));
        assert!(!on_base("docs-link.md"));
        assert!(!on_base("./"));
    }

    #[test]
    fn on_main_fails_when_the_base_ref_cannot_be_read() {
        let sandbox = Sandbox::new();
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        let clone = worktree.path.clone();
        sandbox.run(&clone, &["update-ref", "-d", "refs/remotes/origin/main"]);

        let paths = ["docs/workflow.md".to_string()];
        let error = sandbox.git.on_main(&worktree, &paths).unwrap_err();
        // Git's own error, not an empty list that calls every doc absent.
        let shown = error.to_string();
        assert!(
            shown.contains("ls-tree") && shown.contains("origin/main"),
            "{shown}"
        );
    }

    #[test]
    fn changed_paths_names_both_sides_of_a_rename_and_paths_git_would_quote() {
        let sandbox = Sandbox::new();
        sandbox.push_to_main("other", "yard/src/store/old.rs", "old\n");
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        let path = worktree.path.clone();
        fs::create_dir_all(path.join("docs")).unwrap();
        fs::create_dir_all(path.join("yard/src/store")).unwrap();
        sandbox.write(&path, "yard/src/store/caf\u{e9}.rs", "x\n");
        sandbox.write(&path, "yard/src/store/tab\tname.rs", "x\n");
        // Last: git mv prunes the directory it empties.
        sandbox.run(&path, &["mv", "yard/src/store/old.rs", "docs/old.rs"]);
        sandbox.run(&path, &["add", "-A"]);
        sandbox.run(&path, &["commit", "--quiet", "-m", "move and add"]);

        let paths = sandbox.git.changed_paths(&worktree).unwrap();
        for expected in [
            "yard/src/store/old.rs",
            "docs/old.rs",
            "yard/src/store/caf\u{e9}.rs",
            "yard/src/store/tab\tname.rs",
        ] {
            assert!(
                paths.contains(&expected.to_string()),
                "{expected} not in {paths:?}"
            );
        }
    }

    /// `pushed_paths` reads the commits of the source it is given, one by
    /// one: an edit a later commit reverts is still in the push, a commit
    /// that is not the worktree's head is read as itself, and a source git
    /// cannot read is an error, not an empty list.
    #[test]
    fn pushed_paths_reads_the_commits_of_the_source() {
        let sandbox = Sandbox::new();
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        let path = worktree.path.clone();
        sandbox.write(&path, "src/lib.rs", "one\n");
        sandbox.git.commit(&worktree, "t-7: code").unwrap();
        let code = sandbox.git.current_head(&worktree).unwrap();
        sandbox.write(&path, ".github/workflows/ci.yml", "on: push\n");
        sandbox.git.commit(&worktree, "t-7: ci").unwrap();
        let workflow = sandbox.git.current_head(&worktree).unwrap();
        sandbox.run(&path, &["rm", "--quiet", ".github/workflows/ci.yml"]);
        sandbox.git.commit(&worktree, "t-7: revert ci").unwrap();

        // At the head the net diff holds no workflow; the commits do.
        let net = sandbox.git.changed_paths(&worktree).unwrap();
        assert!(
            !net.iter().any(|path| path.starts_with(".github")),
            "{net:?}"
        );
        let head = sandbox.git.pushed_paths(&worktree, "HEAD").unwrap();
        assert!(
            head.contains(&".github/workflows/ci.yml".to_string()),
            "{head:?}"
        );
        // A source that is not the head is read as itself.
        let earlier = sandbox.git.pushed_paths(&worktree, &code.0).unwrap();
        assert_eq!(earlier, vec!["src/lib.rs".to_string()]);
        let named = sandbox.git.pushed_paths(&worktree, &workflow.0).unwrap();
        assert!(
            named.contains(&".github/workflows/ci.yml".to_string()),
            "{named:?}"
        );
        // One git cannot read is an error.
        for bad in [
            "0123456789abcdef0123456789abcdef01234567",
            "no-such-ref",
            "--all",
            "",
        ] {
            assert!(sandbox.git.pushed_paths(&worktree, bad).is_err(), "{bad}");
        }
    }

    /// A second host: its own clones and worktrees, cloned from the same
    /// remote.
    fn other_host(sandbox: &Sandbox) -> LiveGit {
        let git = LiveGit::new(
            sandbox.root.join("clones-b"),
            sandbox.root.join("worktrees-b"),
        );
        let clone = git.clones.join(REPO);
        fs::create_dir_all(clone.parent().unwrap()).unwrap();
        sandbox.clone_to(&clone);
        git
    }

    /// A binary file already dirty that changes again shows in the diff: the
    /// patch's `index` line carries the file's new hash, so a command that
    /// rewrites it is seen (F-2734).
    #[test]
    fn the_worktree_diff_differs_when_a_dirty_binary_file_changes_again() {
        let sandbox = Sandbox::new();
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        sandbox.write(&worktree.path, "a.bin", "\0one");
        sandbox.git.commit(&worktree, "t-7: bin").unwrap();
        sandbox.write(&worktree.path, "a.bin", "\0two");
        let before = sandbox.git.worktree_diff(&worktree).unwrap();
        assert!(before.contains("Binary files"), "{before}");
        sandbox.write(&worktree.path, "a.bin", "\0three");
        let after = sandbox.git.worktree_diff(&worktree).unwrap();
        assert!(after.contains("Binary files"), "{after}");
        assert_ne!(before, after);
    }

    /// Two reads of one worktree at once each get the whole diff.
    #[test]
    fn concurrent_worktree_diffs_of_one_worktree_each_see_the_new_file() {
        let sandbox = Sandbox::new();
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        sandbox.write(&worktree.path, "lib.rs", "fn one() {}\n");
        sandbox.git.commit(&worktree, "t-7: lib").unwrap();
        sandbox.write(&worktree.path, "new.rs", "fn new() {}\n");
        std::thread::scope(|scope| {
            let reads: Vec<_> = (0..8)
                .map(|_| scope.spawn(|| sandbox.git.worktree_diff(&worktree)))
                .collect();
            for read in reads {
                let diff = read.join().unwrap().unwrap();
                assert!(diff.contains("+++ b/new.rs"), "{diff}");
            }
        });
    }

    /// review-rounds.md section 2e: the worktree's diff against its head
    /// holds a change to a tracked file and a new untracked file whole, and
    /// is empty with nothing changed. Reading it leaves the head and the
    /// files where they were.
    #[test]
    fn the_worktree_diff_holds_an_untracked_new_file() {
        let sandbox = Sandbox::new();
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        sandbox.write(&worktree.path, "lib.rs", "fn one() {}\n");
        let head = sandbox.git.commit(&worktree, "t-7: lib").unwrap();
        assert_eq!(sandbox.git.worktree_diff(&worktree).unwrap(), "");

        sandbox.write(&worktree.path, "tests/drops.rs", "#[test]\nfn drops() {}\n");
        let diff = sandbox.git.worktree_diff(&worktree).unwrap();
        assert!(diff.contains("new file mode"), "{diff}");
        assert!(diff.contains("+++ b/tests/drops.rs"), "{diff}");
        assert!(diff.contains("+fn drops() {}"), "{diff}");
        assert!(diff.ends_with('\n'), "{diff:?}");

        sandbox.write(&worktree.path, "lib.rs", "fn one() {}\nfn two() {}\n");
        let diff = sandbox.git.worktree_diff(&worktree).unwrap();
        assert!(diff.contains("+fn two() {}"), "{diff}");
        assert!(diff.contains("+++ b/tests/drops.rs"), "{diff}");
        assert_eq!(sandbox.git.current_head(&worktree).unwrap(), head);
        // The read leaves the real index as it was: no intent-to-add entry.
        let staged = sandbox.run(&worktree.path, &["ls-files", "--", "tests/drops.rs"]);
        assert_eq!(staged, "", "the real index was changed");
        // A save after the read holds the new file.
        let saved = sandbox.git.save_wip(&worktree).unwrap();
        let file = format!("{}:tests/drops.rs", saved.0);
        assert!(
            sandbox
                .run(&worktree.path, &["show", &file])
                .contains("fn drops()")
        );
    }

    /// parks.md section 3: a clean worktree's save pushes its head to the
    /// wip ref, and the branch is not pushed.
    #[test]
    fn a_clean_save_pushes_the_head_to_the_wip_ref_and_not_the_branch() {
        let sandbox = Sandbox::new();
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        sandbox.write(&worktree.path, "work", "one\n");
        let head = sandbox.git.commit(&worktree, "t-7: work").unwrap();
        assert_eq!(sandbox.git.save_wip(&worktree).unwrap(), head);
        assert_eq!(sandbox.remote_head("refs/yard/wip/yard/t-7"), head.0);
        let remote = sandbox.root.join("remote.git");
        let branches = sandbox.run(&remote, &["branch", "--list", "yard/t-7"]);
        assert_eq!(branches, "");
    }

    /// The saved head goes to the named branch; a branch that holds it as
    /// its head is left alone, and one that has moved past it is not moved
    /// back and not reported as holding it.
    #[test]
    fn a_saved_head_goes_to_its_branch_and_a_branch_past_it_is_refused() {
        let sandbox = Sandbox::new();
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        sandbox.write(&worktree.path, "work", "one\n");
        let head = sandbox.git.commit(&worktree, "t-7: work").unwrap();
        let saved = sandbox.git.save_wip(&worktree).unwrap();
        assert_eq!(saved, head);

        assert!(
            sandbox
                .git
                .push_saved(REPO, TICKET, &saved, "fix/out")
                .unwrap()
        );
        assert_eq!(sandbox.remote_head("fix/out"), saved.0);
        assert!(
            !sandbox
                .git
                .push_saved(REPO, TICKET, &saved, "fix/out")
                .unwrap()
        );

        // Someone pushes on top of it.
        sandbox.write(&worktree.path, "more", "two\n");
        let past = sandbox.git.commit(&worktree, "t-7: more").unwrap();
        sandbox.run(
            &worktree.path,
            &["push", "origin", "HEAD:refs/heads/fix/out"],
        );
        let error = sandbox
            .git
            .push_saved(REPO, TICKET, &saved, "fix/out")
            .unwrap_err()
            .to_string();
        assert!(error.contains("moved past the saved head"), "{error}");
        assert_eq!(sandbox.remote_head("fix/out"), past.0);
    }

    /// A dirty worktree's save is one commit on the head holding its files,
    /// untracked included and ignored left out; the worktree, its index and
    /// the branch do not move. A fresh worktree on another host starts at
    /// the head with those files uncommitted.
    #[test]
    fn a_dirty_save_leaves_the_worktree_and_another_host_starts_with_the_files_uncommitted() {
        let sandbox = Sandbox::new();
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        let path = &worktree.path;
        sandbox.write(path, ".gitignore", "target/\n");
        sandbox.write(path, "kept", "kept\n");
        let head = sandbox.git.commit(&worktree, "t-7: work").unwrap();
        sandbox.write(path, "README", "changed\n");
        sandbox.write(path, "new", "new\n");
        sandbox.write(path, "target/out", "build output\n");
        fs::remove_file(path.join("kept")).unwrap();
        sandbox.run(path, &["add", "README"]);
        let status = sandbox.run(path, &["status", "--porcelain"]);

        let saved = sandbox.git.save_wip(&worktree).unwrap();
        assert_ne!(saved, head);
        assert_eq!(sandbox.git.head(path).unwrap(), head);
        assert_eq!(sandbox.run(path, &["status", "--porcelain"]), status);
        assert_eq!(sandbox.remote_head("refs/yard/wip/yard/t-7"), saved.0);
        assert_eq!(
            sandbox.run(path, &["rev-parse", &format!("{}^", saved.0)]),
            head.0
        );
        let files = sandbox.run(path, &["ls-tree", "--name-only", "-r", &saved.0]);
        assert_eq!(
            files.lines().collect::<Vec<_>>(),
            [".gitignore", "README", "new"]
        );

        // The branch was pushed once at the push step; the other host starts there.
        sandbox.git.push(&worktree).unwrap();
        let other = other_host(&sandbox);
        let moved = other.worktree(REPO, TICKET).unwrap();
        let there = &moved.path;
        assert_eq!(other.head(there).unwrap(), head);
        assert_eq!(
            fs::read_to_string(there.join("README")).unwrap(),
            "changed\n"
        );
        assert_eq!(fs::read_to_string(there.join("new")).unwrap(), "new\n");
        assert!(!there.join("kept").exists());
        assert!(!there.join("target").exists());
        assert_eq!(sandbox.run(there, &["diff", "--cached", "--name-only"]), "");
        let status = sandbox.run(there, &["status", "--porcelain"]);
        let mut lines: Vec<_> = status.lines().map(str::trim).collect();
        lines.sort();
        assert_eq!(lines, ["?? new", "D kept", "M README"]);
    }

    /// A saved head that does not descend from the branch's pushed head is
    /// not used: the other host starts from the branch.
    #[test]
    fn a_saved_head_not_descending_from_the_branch_is_not_used() {
        let sandbox = Sandbox::new();
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        sandbox.write(&worktree.path, "work", "one\n");
        let old = sandbox.git.commit(&worktree, "t-7: one").unwrap();
        sandbox.git.save_wip(&worktree).unwrap();
        sandbox.write(&worktree.path, "work", "two\n");
        sandbox.git.commit(&worktree, "t-7: two").unwrap();
        // Someone resets the remote branch to a commit off the saved line.
        sandbox.git.reset(&worktree, &old).unwrap();
        sandbox.write(&worktree.path, "other", "x\n");
        let pushed = sandbox.git.commit(&worktree, "t-7: other").unwrap();
        sandbox.git.push(&worktree).unwrap();
        let remote = sandbox.root.join("remote.git");
        let line = sandbox.run(&remote, &["rev-parse", "refs/yard/wip/yard/t-7"]);
        assert_eq!(line, old.0);
        // Saved `old` is an ancestor of the branch, not a descendant: used
        // only when it descends, so the branch wins.
        let other = other_host(&sandbox);
        let moved = other.worktree(REPO, TICKET).unwrap();
        assert_eq!(other.head(&moved.path).unwrap(), pushed);
    }

    /// An ordinary commit whose subject is the one a save carries is not a
    /// save: the other host starts at it, with its files committed.
    #[test]
    fn a_real_commit_with_the_save_subject_is_not_taken_for_a_save() {
        let sandbox = Sandbox::new();
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        sandbox.write(&worktree.path, "work", "one\n");
        let real = sandbox
            .git
            .commit(&worktree, crate::ports::git::WIP_SUBJECT)
            .unwrap();
        sandbox.git.save_wip(&worktree).unwrap();
        let other = other_host(&sandbox);
        let moved = other.worktree(REPO, TICKET).unwrap();
        assert_eq!(other.head(&moved.path).unwrap(), real);
        assert_eq!(sandbox.run(&moved.path, &["status", "--porcelain"]), "");
    }

    /// The wip ref is deleted with the branch.
    #[test]
    fn deleting_the_branch_deletes_its_wip_ref() {
        let sandbox = Sandbox::new();
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        sandbox.write(&worktree.path, "work", "one\n");
        sandbox.git.commit(&worktree, "t-7: work").unwrap();
        sandbox.git.push(&worktree).unwrap();
        sandbox.git.save_wip(&worktree).unwrap();
        sandbox.git.delete_branch(REPO, TICKET, None).unwrap();
        let remote = sandbox.root.join("remote.git");
        let refs = sandbox.run(&remote, &["for-each-ref", "--format=%(refname)"]);
        assert_eq!(refs, "refs/heads/main");
    }

    /// A branch on the remote for the ticket to work on, as another checkout
    /// pushed it.
    fn imported_branch(sandbox: &Sandbox, name: &str) {
        let other = sandbox.checkout("importer");
        sandbox.run(&other, &["checkout", "--quiet", "-b", name]);
        sandbox.write(&other, "old", "work\n");
        sandbox.run(&other, &["add", "old"]);
        sandbox.run(&other, &["commit", "--quiet", "-m", "old work"]);
        sandbox.run(&other, &["push", "--quiet", "origin", name]);
    }

    /// A ticket on an imported branch has its saved head and files restored
    /// on another host, though `worktree_on` makes the local branch before
    /// the worktree is added; and deleting the branch deletes the ref the
    /// saves went to, which is named for the ticket's branch, not the
    /// imported one.
    #[test]
    fn an_imported_branch_ticket_restores_saved_work_and_deletes_the_ref_it_saved_to() {
        let sandbox = Sandbox::new();
        imported_branch(&sandbox, "fix/thing");
        let worktree = sandbox
            .git
            .worktree_on(REPO, TICKET, "fix/thing")
            .unwrap()
            .unwrap();
        sandbox.write(&worktree.path, "built", "one\n");
        let head = sandbox.git.commit(&worktree, "t-7: built").unwrap();
        sandbox.write(&worktree.path, "dirty", "two\n");
        sandbox.git.save_wip(&worktree).unwrap();

        let other = other_host(&sandbox);
        let moved = other
            .worktree_on(REPO, TICKET, "fix/thing")
            .unwrap()
            .unwrap();
        assert_eq!(other.head(&moved.path).unwrap(), head);
        assert_eq!(
            fs::read_to_string(moved.path.join("dirty")).unwrap(),
            "two\n"
        );
        assert_eq!(
            sandbox.run(&moved.path, &["status", "--porcelain"]),
            "?? dirty"
        );
        // The branch still pushes to the imported one.
        assert_eq!(other.push(&moved).unwrap(), head);
        assert_eq!(sandbox.remote_head("fix/thing"), head.0);

        sandbox
            .git
            .delete_branch(REPO, TICKET, Some("fix/thing"))
            .unwrap();
        let remote = sandbox.root.join("remote.git");
        let refs = sandbox.run(&remote, &["for-each-ref", "--format=%(refname)"]);
        assert_eq!(refs, "refs/heads/main");
    }

    /// A saved head that does not descend from the imported branch's head is
    /// not used by a worktree on it.
    #[test]
    fn a_saved_head_off_the_imported_branch_is_not_used() {
        let sandbox = Sandbox::new();
        imported_branch(&sandbox, "fix/thing");
        let worktree = sandbox
            .git
            .worktree_on(REPO, TICKET, "fix/thing")
            .unwrap()
            .unwrap();
        // The branch moves on after the save, as someone's push.
        sandbox.write(&worktree.path, "mine", "x\n");
        sandbox.git.commit(&worktree, "t-7: mine").unwrap();
        sandbox.git.save_wip(&worktree).unwrap();
        let other = sandbox.checkout("mover");
        sandbox.run(&other, &["checkout", "--quiet", "fix/thing"]);
        sandbox.write(&other, "theirs", "y\n");
        sandbox.run(&other, &["add", "theirs"]);
        sandbox.run(&other, &["commit", "--quiet", "-m", "theirs"]);
        sandbox.run(&other, &["push", "--quiet", "origin", "fix/thing"]);

        let b = other_host(&sandbox);
        let moved = b.worktree_on(REPO, TICKET, "fix/thing").unwrap().unwrap();
        assert_eq!(
            b.head(&moved.path).unwrap().0,
            sandbox.remote_head("fix/thing")
        );
        assert!(!moved.path.join("mine").exists());
    }

    /// A job may force-add a file `.gitignore` covers and then fail: the save
    /// keeps the staged file, which `add --all` alone would leave out.
    #[test]
    fn a_save_keeps_a_force_added_ignored_file() {
        let sandbox = Sandbox::new();
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        let path = &worktree.path;
        sandbox.write(path, ".gitignore", "secret.txt\n");
        sandbox.git.commit(&worktree, "t-7: ignore").unwrap();
        sandbox.write(path, "secret.txt", "kept\n");
        sandbox.run(path, &["add", "--force", "secret.txt"]);
        let status = sandbox.run(path, &["status", "--porcelain"]);

        let saved = sandbox.git.save_wip(&worktree).unwrap();
        let files = sandbox.run(path, &["ls-tree", "--name-only", "-r", &saved.0]);
        assert!(files.lines().any(|file| file == "secret.txt"), "{files}");
        assert_eq!(sandbox.run(path, &["status", "--porcelain"]), status);
    }

    /// A pass that died after the worktree was added and before the saved
    /// files were laid over it leaves a half-made worktree beside the real
    /// path, not at it: the next attempt makes it again, with the files.
    #[test]
    fn a_restore_a_crash_cut_short_is_made_again_with_the_saved_files() {
        let sandbox = Sandbox::new();
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        sandbox.write(&worktree.path, "built", "one\n");
        let head = sandbox.git.commit(&worktree, "t-7: built").unwrap();
        sandbox.git.push(&worktree).unwrap();
        sandbox.write(&worktree.path, "dirty", "two\n");
        sandbox.git.save_wip(&worktree).unwrap();

        let other = other_host(&sandbox);
        let clone = other.clones.join(REPO);
        let real = other.located(Path::new(REPO), TICKET);
        let staging = super::restoring(&real.path);
        sandbox.run(&clone, &["fetch", "--quiet", "origin"]);
        fs::create_dir_all(staging.parent().unwrap()).unwrap();
        sandbox.run(
            &clone,
            &[
                "worktree",
                "add",
                "-b",
                "yard/t-7",
                staging.to_str().unwrap(),
                "origin/yard/t-7",
            ],
        );
        assert!(!real.path.exists());

        let moved = other.worktree(REPO, TICKET).unwrap();
        assert_eq!(other.head(&moved.path).unwrap(), head);
        assert_eq!(
            fs::read_to_string(moved.path.join("dirty")).unwrap(),
            "two\n"
        );
        assert!(!staging.exists());
    }

    /// `workflows` reads each workflow file at the head, committed ones only.
    #[test]
    fn workflows_are_the_workflow_files_at_the_head() {
        let sandbox = Sandbox::new();
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        assert_eq!(
            sandbox.git.workflows(&worktree).unwrap(),
            Vec::<String>::new()
        );
        sandbox.write(&worktree.path, ".github/workflows/b.yml", "on: push\n");
        sandbox.write(
            &worktree.path,
            ".github/workflows/a.yml",
            "on: pull_request\n",
        );
        sandbox.git.commit(&worktree, "t-7: ci").unwrap();
        sandbox.write(&worktree.path, ".github/workflows/c.yml", "uncommitted\n");
        let texts = sandbox.git.workflows(&worktree).unwrap();
        let texts: Vec<_> = texts.iter().map(|text| text.trim()).collect();
        assert_eq!(texts, ["on: pull_request", "on: push"]);
    }

    /// The push compare measures the head against main as fetched now, not
    /// as the clone last saw it: a branch that merged a main whose workflow
    /// changed, with the clone's `origin/main` from before that change, holds
    /// no workflow edit of its own; one that then edits the workflow does.
    #[test]
    fn a_merge_of_a_main_the_clone_had_not_fetched_is_no_workflow_edit() {
        let sandbox = Sandbox::new();
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        let path = &worktree.path;
        sandbox.write(path, "work", "one\n");
        sandbox.git.commit(&worktree, "t-7: work").unwrap();
        sandbox.git.push(&worktree).unwrap();
        sandbox.push_to_main("other", ".github/workflows/ci.yml", "on: push\n");
        // Merged by URL, so the clone's `origin/main` stays at the seed.
        let remote = sandbox.root.join("remote.git");
        sandbox.run(
            path,
            &["fetch", "--quiet", remote.to_str().unwrap(), "main"],
        );
        sandbox.run(path, &["merge", "--quiet", "--no-edit", "FETCH_HEAD"]);
        let stale = sandbox.run(path, &["rev-parse", "refs/remotes/origin/main"]);
        assert_ne!(stale, sandbox.remote_head("main"));

        let read = sandbox.git.workflow_files(&worktree).unwrap();
        assert_eq!(read.files.len(), 1);
        assert_eq!(read.files[0].base.as_deref(), Some("on: push\n"));
        assert_eq!(
            crate::conductor::workflow_edits(&read.files),
            crate::conductor::WorkflowEdits::default()
        );

        sandbox.write(path, ".github/workflows/ci.yml", "on: pull_request\n");
        sandbox.git.commit(&worktree, "t-7: ci").unwrap();
        let read = sandbox.git.workflow_files(&worktree).unwrap();
        let edits = crate::conductor::workflow_edits(&read.files);
        assert_eq!(edits.paths, [".github/workflows/ci.yml"]);
    }

    /// The close's compare reads `refs/yard/closed/<ticket>`, the ref the
    /// save updates, not the push branch (parks.md section 3b).
    #[test]
    fn the_close_compares_against_the_closed_ref_not_the_branch() {
        let sandbox = Sandbox::new();
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        sandbox.write(
            &worktree.path,
            ".github/workflows/a.yml",
            "on: push\njobs: {}\n",
        );
        sandbox.git.commit(&worktree, "t-7: ci").unwrap();
        // The branch holds the workflow; the closed ref does not exist.
        sandbox.git.push(&worktree).unwrap();
        let compared = sandbox.git.closed_workflows(REPO, TICKET).unwrap().unwrap();
        assert_eq!(compared.files.len(), 1);
        assert_eq!(compared.files[0].remote, None);
        // Once the closed ref holds it, the compare sees it there.
        let remote = sandbox.root.join("remote.git");
        let head = sandbox.git.current_head(&worktree).unwrap();
        sandbox.run(&remote, &["update-ref", "refs/yard/closed/t-7", &head.0]);
        let compared = sandbox.git.closed_workflows(REPO, TICKET).unwrap().unwrap();
        assert!(compared.files[0].remote.is_some());
    }

    /// A bundle of a recorded commit is that commit, though the worktree
    /// has since changed.
    #[test]
    fn a_recorded_commit_is_bundled_though_the_worktree_changed() {
        let sandbox = Sandbox::new();
        let (_, _) = dirty(&sandbox);
        let held = sandbox.git.closed_commit_for_test(REPO, TICKET);
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        sandbox.write(&worktree.path, "untracked", "changed again\n");
        let bundled = sandbox
            .git
            .bundle_with(
                REPO,
                TICKET,
                crate::ports::git::live::bundle::Outgoing::Commit(held.clone()),
                true,
            )
            .unwrap()
            .unwrap();
        assert_eq!(bundled.commit, held);
        assert!(bundled.bundle.is_some());
    }
}
