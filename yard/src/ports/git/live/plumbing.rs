//! [`LiveGit`]'s own helpers: credentials, running git, clone locks,
//! worktrees, commits and files at a commit.

use super::*;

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
    /// A test's environment is the lane's it runs in, whose `YARD_CONFIG`
    /// names the live `yardd`: under test there is none (t-905).
    pub(crate) fn credential_config_from_env() -> Option<PathBuf> {
        if cfg!(test) {
            return None;
        }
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
    pub(crate) fn have_commit(&self, repo: &str, commit: &str) -> Result<(), PortError> {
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
    pub(crate) fn check_host_identity(&self) -> Result<(), PortError> {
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
    pub(crate) fn credential_helper(&self) -> String {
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
    /// helper and no URL, or with neither, no `YARD_URL`. A `None` value
    /// removes the name. When the file cannot be written this is an error: nothing
    /// starts, rather than git running with a file yard did not write.
    pub fn env(&self) -> Result<Vec<(&'static str, Option<OsString>)>, PortError> {
        self.env_at(&self.clones.join(GLOBAL_CONFIG))
    }

    /// Write the same isolated configuration at a job-specific path.
    pub(crate) fn env_at(
        &self,
        file: &Path,
    ) -> Result<Vec<(&'static str, Option<OsString>)>, PortError> {
        write_global_config(file, &self.credential_helper(), &self.identity)
            .map_err(|error| failed(format!("{}: {error}", file.display())))?;
        let mut env = vec![
            ("GIT_CONFIG_NOSYSTEM", Some(OsString::from("1"))),
            ("GIT_CONFIG_GLOBAL", Some(file.as_os_str().to_os_string())),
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
            // Named neither: the helper never reaches a `yardd` an
            // inherited `YARD_URL` names, as a lane's names the live one to
            // a test run in it (t-905). Under test, nor one its
            // `YARD_CONFIG` names.
            (None, None) => {
                env.push(("YARD_URL", None));
                if cfg!(test) {
                    env.push(("YARD_CONFIG", None));
                }
            }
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
    pub(super) fn set_credentials(
        &self,
        relative: &Path,
        clone: &Path,
        path: &Path,
    ) -> Result<(), PortError> {
        let extension = ["config", "--get", "extensions.worktreeConfig"];
        if self.git(clone, &extension).unwrap_or_default() != "true" {
            let _clone = self.lock_clone(relative)?;
            self.git(clone, &["config", "extensions.worktreeConfig", "true"])?;
        }
        self.set_worktree_credentials(path)
    }

    /// Write the worktree's helper settings in one step: a lane job's git
    /// may read the file at any moment, and between the separate writes a
    /// helper-less state shows, or the empty reset with no helper after it.
    /// The edits are made to a copy under git's own lock name and moved over
    /// the file, so a reader sees the old settings or the new, and a git
    /// that writes the file meanwhile is waited for.
    pub(super) fn set_worktree_credentials(&self, path: &Path) -> Result<(), PortError> {
        let helper = self.credential_helper();
        let args = [
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            "config.worktree",
        ];
        let file = PathBuf::from(self.git(path, &args)?);
        let lock = file.with_file_name("config.worktree.lock");
        let mut tries = 0;
        loop {
            match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&lock)
            {
                Ok(_) => break,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists && tries < 100 => {
                    tries += 1;
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(error) => return Err(failed(format!("{}: {error}", lock.display()))),
            }
        }
        let written = self.edit_credentials(path, &file, &lock, &helper);
        if written.is_err() {
            let _ = fs::remove_file(&lock);
        }
        written
    }

    /// Copy `file` to `lock`, set the helper settings in the copy and move
    /// it over `file`.
    fn edit_credentials(
        &self,
        path: &Path,
        file: &Path,
        lock: &Path,
        helper: &str,
    ) -> Result<(), PortError> {
        if file.exists() {
            fs::copy(file, lock).map_err(|error| failed(format!("{}: {error}", lock.display())))?;
        }
        // The empty value drops any helper set before this one.
        for (key, values) in [
            (CREDENTIAL_HELPER, vec!["", helper]),
            (USE_HTTP_PATH, vec!["true"]),
        ] {
            let lock = lock.to_string_lossy();
            // Exit 5: nothing to unset.
            let unset = ["config", "--file", lock.as_ref(), "--unset-all", key];
            let unset = self.run(path, &unset)?;
            if !unset.success && unset.code != Some(5) {
                return Err(unset.failure(&["config", "--unset-all", key]));
            }
            for value in values {
                self.git(
                    path,
                    &["config", "--file", lock.as_ref(), "--add", key, value],
                )?;
            }
        }
        fs::rename(lock, file).map_err(|error| failed(format!("{}: {error}", file.display())))
    }

    /// Where the ticket's worktree is and the branch it is on: a function of
    /// the repo path and the ticket alone.
    pub(super) fn located(&self, relative: &Path, ticket: TicketId) -> Worktree {
        Worktree {
            path: self.worktrees.join(relative).join(ticket.to_string()),
            branch: format!("yard/{ticket}"),
        }
    }

    /// Where the ticket's scratch checkout of a commit is made
    /// ([`Git::scratch_checkout`]): beside its worktree, detached, on no
    /// branch of its own.
    pub(super) fn scratch_located(&self, relative: &Path, ticket: TicketId) -> Worktree {
        Worktree {
            path: self
                .worktrees
                .join(relative)
                .join(format!("{ticket}-check")),
            branch: format!("yard/{ticket}-check"),
        }
    }

    /// Remove the ticket's scratch checkout and its registration, with the
    /// clone's lock held by the caller.
    pub(super) fn drop_scratch(
        &self,
        clone: &Path,
        relative: &Path,
        ticket: TicketId,
    ) -> Result<(), PortError> {
        let scratch = self.scratch_located(relative, ticket).path;
        if scratch.exists() {
            let args = [
                "worktree".as_ref(),
                "remove".as_ref(),
                "--force".as_ref(),
                "--force".as_ref(),
                scratch.as_os_str(),
            ];
            let removed = self.run(clone, &args)?;
            if !removed.success && scratch.exists() {
                if self.registered(clone, &scratch)? || !self.inside_root(&scratch)? {
                    return Err(removed.failure(&args));
                }
                fs::remove_dir_all(&scratch).map_err(|error| {
                    failed(format!("cannot remove {}: {error}", scratch.display()))
                })?;
            }
            self.git(clone, &["worktree", "prune"])?;
        }
        Ok(())
    }

    /// The files among `paths` (literal, not patterns) that have a line
    /// matching the extended regex `pattern` in `tree`.
    pub(super) fn grep_files(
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
    pub(super) fn separators(
        &self,
        worktree: &Worktree,
        tree: &str,
        path: &str,
    ) -> Result<usize, PortError> {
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
    pub(super) fn git<S: AsRef<OsStr>>(&self, dir: &Path, args: &[S]) -> Result<String, PortError> {
        let output = self.run(dir, args)?;
        if output.success {
            Ok(output.stdout.trim().to_string())
        } else {
            Err(output.failure(args))
        }
    }

    pub(super) fn run<S: AsRef<OsStr>>(&self, dir: &Path, args: &[S]) -> Result<Output, PortError> {
        self.run_env(dir, args, &[])
    }

    /// [`LiveGit::git`] with `env` set for git.
    pub(super) fn git_env<S: AsRef<OsStr>>(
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
    pub(super) fn run_env<S: AsRef<OsStr>>(
        &self,
        dir: &Path,
        args: &[S],
        env: &[(&str, &OsStr)],
    ) -> Result<Output, PortError> {
        let mut command = Command::new("git");
        command.args(["-c", "core.fsync=committed", "-c", "core.fsyncMethod=batch"]);
        command.arg("-C").arg(dir).args(args);
        self.run_command(command, &describe(args), env)
    }

    /// Run `command`, shown in errors as `shown`, as [`LiveGit::run_env`]
    /// runs git: no inherited `GIT_` name, this yard's git settings, `env`,
    /// and the adapter's timeout.
    pub(super) fn run_command(
        &self,
        command: Command,
        shown: &str,
        env: &[(&str, &OsStr)],
    ) -> Result<Output, PortError> {
        let (status, stdout, stderr) = self.run_captured(command, shown, env)?;
        Ok(Output {
            success: status.success(),
            code: status.code(),
            stdout: read_all(stdout),
            stderr: read_all(stderr),
        })
    }

    /// [`LiveGit::run_command`], giving the files its output went to, for a
    /// caller that needs the bytes as they are.
    pub(super) fn run_captured(
        &self,
        mut command: Command,
        shown: &str,
        env: &[(&str, &OsStr)],
    ) -> Result<(ExitStatus, File, File), PortError> {
        let program = command.get_program().to_string_lossy().into_owned();
        // Output goes to unlinked temp files, not pipes: a hook's background
        // child can inherit them, but nothing here waits for it to let go.
        let (stdout, stderr) = (capture_file(shown)?, capture_file(shown)?);
        command
            .stdin(Stdio::null())
            .stdout(duplicate(&stdout, shown)?)
            .stderr(duplicate(&stderr, shown)?)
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
            .map_err(|error| failed(format!("{shown}: cannot start {program}: {error}")))?;
        let status = match wait_within(&mut child, self.timeout) {
            Ok(Some(status)) => status,
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(failed(format!(
                    "{shown}: timed out after {:?}",
                    self.timeout
                )));
            }
            Err(error) => return Err(failed(format!("{shown}: {error}"))),
        };
        Ok((status, stdout, stderr))
    }

    /// Take the clone's lock, waiting for it. Every command that writes the
    /// clone's shared refs or worktree list holds it: fetch, push, worktree
    /// add, remove and prune. Git refuses a second writer to a ref with
    /// `cannot lock ref` rather than waiting, so two lanes in one clone
    /// queue here instead.
    pub(super) fn lock_clone(&self, relative: &Path) -> Result<CloneLock, PortError> {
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
    /// worktree's path below the root, less the ticket. Every caller fetches
    /// or pushes, so the worktree's credential helper is set again to this
    /// yard's when it names another: a worktree made before a deploy would
    /// otherwise run the old binary, which may not read the new config.
    pub(super) fn lock_clone_of(&self, worktree: &Worktree) -> Result<CloneLock, PortError> {
        let lock = self.lock_clone_at(&worktree.path)?;
        self.refresh_worktree_credentials(&worktree.path)?;
        Ok(lock)
    }

    /// Set the worktree's helper again unless it is already this yard's.
    fn refresh_worktree_credentials(&self, path: &Path) -> Result<(), PortError> {
        let args = ["config", "--worktree", "--get-all", CREDENTIAL_HELPER];
        let current = self.run(path, &args)?;
        let expected = format!("\n{}\n", self.credential_helper());
        if current.success && current.stdout == expected {
            return Ok(());
        }
        self.set_worktree_credentials(path)
    }

    /// The lock of the clone the lane worktree at `path` belongs to.
    pub(super) fn lock_clone_at(&self, path: &Path) -> Result<CloneLock, PortError> {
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
    pub(crate) fn add_base_worktree(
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
    pub(crate) fn ready_slot_checkout(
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
    pub(crate) fn lacks_base(&self, lane: &Path, base: &str) -> Result<bool, PortError> {
        let rev = format!("refs/remotes/{REMOTE}/{base}");
        self.contains(lane, &rev, "HEAD").map(|held| !held)
    }

    /// Remove the worktree at `checkout`, made by [`LiveGit::add_base_worktree`]
    /// from the lane at `lane`, and prune the clone's list of worktrees. A
    /// `checkout` already gone is no error. Holds the clone's lock.
    pub(crate) fn remove_base_worktree(
        &self,
        lane: &Path,
        checkout: &Path,
    ) -> Result<(), PortError> {
        let _clone = self.lock_clone_at(lane)?;
        if checkout.exists() {
            let checkout = path_text(checkout)?;
            self.git(lane, &["worktree", "remove", "--force", checkout])?;
        }
        self.git(lane, &["worktree", "prune"])?;
        Ok(())
    }

    /// Push exactly `commit` to the branch, so a moving `HEAD` cannot change
    /// what is sent, and return the commit pushed.
    ///
    /// A branch that tracks a remote one (see [`Git::worktree_on`]) is pushed
    /// only over the commit the clone last saw there, `origin/<branch>`, and
    /// only as a fast-forward of it. Git checks that lease on the remote as
    /// it updates the ref, so a branch deleted there since is never made
    /// again: the push fails with [`PortError::BranchMissing`].
    ///
    /// A head beside the remote head, with the same first parent (a job
    /// amended a pushed commit), is pushed as a merge: a commit with the
    /// head's tree, message and author and the remote head and the head as
    /// its parents ([`LiveGit::merge_sibling`]), whatever this ticket pushed
    /// last. Nothing is force-pushed and the remote head stays an ancestor.
    ///
    /// Any other head that rewrote the remote head (a job amended or rebased a
    /// pushed commit) is rebuilt on it only when the remote head is
    /// `own_last_push`, the commit the conductor knows this ticket pushed
    /// last ([`LiveGit::rebuild_on`]): the commit pushed is then not `commit`
    /// but one with its tree on top of that commit (parks.md, "A rewritten
    /// pushed head"). Any other remote head, however this clone came to see
    /// it, is never built on: that push is rejected. The worktree's branch
    /// is not moved here: the conductor records the rebuild, then calls
    /// [`Git::move_branch`].
    pub(super) fn push_commit(
        &self,
        worktree: &Worktree,
        commit: &CommitSha,
        own_last_push: Option<&CommitSha>,
    ) -> Result<CommitSha, PortError> {
        let _clone = self.lock_clone_of(worktree)?;
        let path = &worktree.path;
        let Some(target) = self.tracked(path, &worktree.branch)? else {
            let heads = format!("refs/heads/{}", worktree.branch);
            let refspec = format!("{}:{heads}", commit.0);
            let args = ["push", "--quiet", REMOTE, &refspec];
            let push = self.run(path, &args)?;
            if push.success {
                return Ok(commit.clone());
            }
            // Rebuilt only over the remote head the ticket itself pushed last.
            let remote = self.git(path, &["ls-remote", "--heads", REMOTE, &heads])?;
            let seen = format!("refs/remotes/{REMOTE}/{}", worktree.branch);
            let remote = remote.split_whitespace().next().unwrap_or_default();
            if remote.is_empty()
                || !self.exists(path, &seen)?
                || self.git(path, &["rev-parse", &seen])? != remote
                || self.contains(path, remote, &commit.0)?
            {
                return Err(push.failure(&args));
            }
            let rebuilt = match self.merge_sibling(path, commit, remote)? {
                Some(merged) => merged,
                None if own_last_push.map(|own| own.0.as_str()) == Some(remote) => {
                    self.rebuild_on(worktree, commit, remote)?
                }
                None => return Err(push.failure(&args)),
            };
            let lease = format!("--force-with-lease={heads}:{remote}");
            let refspec = format!("{}:{heads}", rebuilt.0);
            self.git(path, &["push", "--quiet", &lease, REMOTE, &refspec])?;
            return Ok(rebuilt);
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
        // The lease would let a push that is not a fast-forward through: a
        // head that is not one is rebuilt on what the lease holds.
        let pushed = match self.contains(path, &seen, &commit.0)? {
            true => commit.clone(),
            false if let Some(merged) = self.merge_sibling(path, commit, &seen)? => merged,
            false if own_last_push.map(|own| own.0.as_str()) == Some(seen.as_str()) => {
                self.rebuild_on(worktree, commit, &seen)?
            }
            false => {
                return Err(failed(format!(
                    "the remote branch is at {seen}, which this ticket did not push last \
                     and the head {} does not hold",
                    commit.0
                )));
            }
        };
        let heads = format!("refs/heads/{target}");
        let lease = format!("--force-with-lease={heads}:{seen}");
        let refspec = format!("{}:{heads}", pushed.0);
        let args = ["push", "--quiet", &lease, REMOTE, &refspec];
        let push = self.run(path, &args)?;
        if push.success {
            return Ok(pushed);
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

    /// [`Git::push_empty`]. The remote is asked for its head, never this
    /// clone's last fetch, and the push holds a lease on what it said.
    pub(super) fn push_empty_commit(
        &self,
        worktree: &Worktree,
        on: &CommitSha,
    ) -> Result<EmptyPush, PortError> {
        let _clone = self.lock_clone_of(worktree)?;
        let path = &worktree.path;
        let target = self
            .tracked(path, &worktree.branch)?
            .unwrap_or_else(|| worktree.branch.clone());
        let heads = format!("refs/heads/{target}");
        let remote = self.git(path, &["ls-remote", "--heads", REMOTE, &heads])?;
        let Some(remote) = remote.split_whitespace().next() else {
            return Err(PortError::BranchMissing {
                port: "git",
                message: format!("the branch `{target}` is not on the remote"),
            });
        };
        let tree = |rev: &str| self.git(path, &["rev-parse", &format!("{rev}^{{tree}}")]);
        if remote != on.0 {
            if !self.exists(path, remote)? {
                self.git(path, &["fetch", "--quiet", REMOTE, &heads])?;
            }
            let line = self.git(path, &["rev-list", "--parents", "-n1", remote])?;
            let parents: Vec<&str> = line.split_whitespace().skip(1).collect();
            let commit = CommitSha(remote.to_string());
            return Ok(
                match parents == [on.0.as_str()] && tree(remote)? == tree(&on.0)? {
                    true => EmptyPush::Pushed(commit),
                    false => EmptyPush::Other(commit),
                },
            );
        }
        let message = "Move the head past a merge with no answer";
        let tree = tree(&on.0)?;
        let commit = self.git(path, &["commit-tree", &tree, "-p", &on.0, "-m", message])?;
        let lease = format!("--force-with-lease={heads}:{}", on.0);
        let refspec = format!("{commit}:{heads}");
        self.git(path, &["push", "--quiet", &lease, REMOTE, &refspec])?;
        Ok(EmptyPush::Pushed(CommitSha(commit)))
    }

    /// When `commit` and `remote` have the same first parent (`commit`
    /// amends `remote`), one commit with the tree, message and author of
    /// `commit` and `remote` then `commit` as its parents, written as
    /// [`LiveGit::rebuild_on`] writes one; else `None`. Only the first
    /// parents are compared: an amended merge of main may have a newer main
    /// as its second (D-894-1).
    pub(super) fn merge_sibling(
        &self,
        path: &Path,
        commit: &CommitSha,
        remote: &str,
    ) -> Result<Option<CommitSha>, PortError> {
        let first = |rev: &str| -> Result<Option<String>, PortError> {
            let line = self.git(path, &["rev-list", "--parents", "-n1", rev])?;
            Ok(line.split_whitespace().nth(1).map(str::to_owned))
        };
        match (first(remote)?, first(&commit.0)?) {
            (Some(ours), Some(theirs)) if ours == theirs => self
                .write_commit(path, commit, &[remote, &commit.0])
                .map(Some),
            _ => Ok(None),
        }
    }

    /// One commit with the tree, message and author of `commit` and `remote`
    /// as its only parent, written with `git commit-tree`, which runs no
    /// hook. The branch is not moved here: [`Git::move_branch`] does that
    /// once the push has succeeded and the conductor has recorded it, so a
    /// push that fails leaves the worktree as the job left it (parks.md, "A rewritten pushed head").
    fn rebuild_on(
        &self,
        worktree: &Worktree,
        commit: &CommitSha,
        remote: &str,
    ) -> Result<CommitSha, PortError> {
        self.write_commit(&worktree.path, commit, &[remote])
    }

    /// A commit with the tree, message and author of `commit` and `parents`,
    /// in order, written with `git commit-tree`.
    fn write_commit(
        &self,
        path: &Path,
        commit: &CommitSha,
        parents: &[&str],
    ) -> Result<CommitSha, PortError> {
        let show = |format: &str| self.git(path, &["show", "-s", "--date=raw", format, &commit.0]);
        let (name, email) = (show("--format=%an")?, show("--format=%ae")?);
        let date = show("--format=%ad")?;
        let message = show("--format=%B")?;
        let env = [
            ("GIT_AUTHOR_NAME", OsStr::new(&name)),
            ("GIT_AUTHOR_EMAIL", OsStr::new(&email)),
            ("GIT_AUTHOR_DATE", OsStr::new(&date)),
        ];
        let tree = format!("{}^{{tree}}", commit.0);
        let mut args = vec!["commit-tree", tree.as_str()];
        for parent in parents {
            args.extend(["-p", parent]);
        }
        args.extend(["-m", message.as_str()]);
        let rebuilt = self.git_env(path, &args, &env)?;
        Ok(CommitSha(rebuilt))
    }

    /// Move the worktree's branch from `from` to `to`, a rebuilt commit with
    /// the same tree, with `git update-ref`: the files and index do not
    /// change.
    pub(super) fn update_branch(
        &self,
        worktree: &Worktree,
        from: &CommitSha,
        to: &CommitSha,
    ) -> Result<(), PortError> {
        let branch = format!("refs/heads/{}", worktree.branch);
        self.git(&worktree.path, &["update-ref", &branch, &to.0, &from.0])?;
        Ok(())
    }

    /// Merges `origin/<main>`, as last fetched, into the worktree's branch.
    pub(super) fn merge_fetched(&self, path: &Path) -> Result<MergeMain, PortError> {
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
            // No conflict: git refused before merging, as for local
            // changes or untracked files the merge would overwrite. Its
            // message names them.
            if paths.is_empty() {
                return Err(PortError::MergeBlocked {
                    port: "git",
                    message: format!("git refused to merge main: {}", merge.stderr.trim()),
                });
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

    /// Whether `work`, a snapshot of the worktree, holds the files the
    /// ticket's [`wip_ref`] on the remote holds.
    fn is_saved(&self, worktree: &Worktree, work: &CommitSha) -> Result<bool, PortError> {
        let path = &worktree.path;
        let wip = wip_ref(&worktree.branch);
        let listed = self.git(path, &["ls-remote", REMOTE, &wip])?;
        let Some(saved) = listed.split_whitespace().next() else {
            return Ok(false);
        };
        let tree = |commit: &str| self.blob_named(path, &format!("{commit}^{{tree}}"));
        Ok(tree(saved)? == tree(&work.0)?)
    }

    /// The merge git refused (`blocked`) for the worktree's uncommitted
    /// work, saved already, as a job that stopped partway leaves it. Files
    /// that differ from the save stay as they are, refused.
    pub(super) fn merge_over_work(
        &self,
        worktree: &Worktree,
        blocked: PortError,
    ) -> Result<MergeMain, PortError> {
        let path = &worktree.path;
        let merging = ["rev-parse", "--verify", "--quiet", "MERGE_HEAD"];
        if self.run(path, &merging)?.success
            || self.pending_save(path)?.is_some()
            || self.uncommitted(path)?.is_empty()
        {
            return Err(blocked);
        }
        let work = self.snapshot(path, "yard: work a stopped job left uncommitted")?;
        if !self.is_saved(worktree, &work)? {
            return Err(blocked);
        }
        let marker = self.merging_work(path)?;
        let before = self.head(path)?;
        write(&marker, &format!("{} {}\n", work.0, before.0))?;
        write(&self.kept_save(path)?, &format!("{}\n", work.0))?;
        self.finish_over_work(worktree, &work, &before)
    }

    /// The work and the head a [`Self::merge_over_work`] that has not
    /// finished started from.
    pub(super) fn unfinished_over_work(
        &self,
        path: &Path,
    ) -> Result<Option<(CommitSha, CommitSha)>, PortError> {
        let marker = self.merging_work(path)?;
        let text = match fs::read_to_string(&marker) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(failed(format!("{}: {error}", marker.display()))),
        };
        let mut shas = text
            .split_whitespace()
            .map(|sha| CommitSha(sha.to_string()));
        match (shas.next(), shas.next()) {
            (Some(work), Some(before)) => Ok(Some((work, before))),
            _ => Err(failed(format!("{}: {text:?}", marker.display()))),
        }
    }

    /// Set `work` aside as the kept save, merge main, and lay the work back,
    /// uncommitted. Where it does not fit the merge cleanly it is committed
    /// on the branch instead and main merged onto that commit, so the
    /// conflict is an ordinary merge in progress. The marker stays until the
    /// end and each step can run again, so a call after a stop anywhere
    /// finishes the same way.
    pub(super) fn finish_over_work(
        &self,
        worktree: &Worktree,
        work: &CommitSha,
        before: &CommitSha,
    ) -> Result<MergeMain, PortError> {
        let path = &worktree.path;
        let marker = self.merging_work(path)?;
        let committed = ["merge-base", "--is-ancestor", &work.0, "HEAD"];
        if !self.run(path, &committed)?.success {
            let kept = self.pending_save(path)?;
            if !kept.is_some_and(|(_, save)| save == work.0) {
                // The work is in the worktree: never set aside, or laid back.
                remove(&marker)?;
                let head = self.head(path)?;
                return match head == *before {
                    true => self.merge_fetched(path),
                    false => Ok(MergeMain::Merged(head)),
                };
            }
            self.abort_merge(worktree)?;
            self.git(path, &["reset", "--quiet", "--hard"])?;
            self.git(path, &["clean", "--quiet", "-fd"])?;
            let merged = match self.merge_fetched(path) {
                Ok(merged) => merged,
                Err(error) => {
                    self.restore_saved(worktree)?;
                    remove(&marker)?;
                    return Err(error);
                }
            };
            if !matches!(merged, MergeMain::Conflict { .. }) {
                let base = format!("--merge-base={}^", work.0);
                let args = ["merge-tree", "--write-tree", &base, "HEAD", &work.0];
                let fits = self.run(path, &args)?;
                match fits.code {
                    Some(0) => {
                        self.restore_saved(worktree)?;
                        remove(&marker)?;
                        let head = self.head(path)?;
                        return Ok(match head == *before {
                            true => MergeMain::UpToDate,
                            false => MergeMain::Merged(head),
                        });
                    }
                    Some(1) => {}
                    _ => return Err(fits.failure(&args)),
                }
            }
        }
        self.abort_merge(worktree)?;
        self.git(path, &["reset", "--quiet", "--hard", &work.0])?;
        self.git(path, &["clean", "--quiet", "-fd"])?;
        if let Some((kept, _)) = self.pending_save(path)? {
            remove(&kept)?;
        }
        let merged = self.merge_fetched(path)?;
        remove(&marker)?;
        Ok(merged)
    }

    fn merging_work(&self, path: &Path) -> Result<PathBuf, PortError> {
        Ok(self.kept_save(path)?.with_file_name("yard-merging-work"))
    }

    /// The commit [`Git::save_wip`] saves: the head when the worktree holds
    /// nothing uncommitted, else a commit of its files on top of the head.
    pub(super) fn wip_commit(&self, worktree: &Worktree) -> Result<CommitSha, PortError> {
        let path = &worktree.path;
        let head = self.head(path)?;
        if let Some((_, save)) = self.pending_save(path)? {
            // A save a reroot kept aside and no job has laid over yet (or a
            // repair's merge deferred): the worktree's files do not hold it,
            // and a save that left it out would replace the one ref that
            // does. The new save is the worktree's files with it merged in.
            let files = self.snapshot(path, WIP_SUBJECT)?;
            let tree = self.merge_save(path, &files.0, &save)?;
            return self.save_commit(path, &tree, &head);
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
                    .and_then(|tree| self.save_commit(path, &tree, &head));
                let _ = fs::remove_file(&index);
                made?
            }
        })
    }

    /// A stopped merge records its main only when rebuilding reproduces the
    /// exact automatic merge. Saves keep one parent for older workers.
    fn save_commit(
        &self,
        path: &Path,
        tree: &str,
        head: &CommitSha,
    ) -> Result<CommitSha, PortError> {
        let merge = self.run(path, &["rev-parse", "--verify", "--quiet", "MERGE_HEAD"])?;
        let mut message = format!("{WIP_SUBJECT}\n\n{WIP_TRAILER}");
        let mut args = vec!["commit-tree", tree, "-p", &head.0];
        let other = merge.stdout.trim();
        if merge.success {
            if let (Ok(rebuilt), Some(automatic)) = (
                self.original_merge(path, &head.0, other),
                self.blob_named(path, "AUTO_MERGE")?,
            ) && rebuilt == automatic
            {
                message.push_str(&format!("\nYard-Merge-Main: {other}"));
            }
        } else if merge.code != Some(1) {
            return Err(merge.failure(&["rev-parse", "--verify", "--quiet", "MERGE_HEAD"]));
        }
        for (name, blob) in self.recorded_beside(path)? {
            if self.blob_named(path, &format!("{tree}:{name}"))?.as_ref() != Some(&blob) {
                continue;
            }
            let encoded = serde_json::to_string(&name).map_err(|e| failed(e.to_string()))?;
            message.push_str(&format!("\nYard-Beside: {blob} {encoded}"));
        }
        args.extend(["-m", &message]);
        self.git(path, &args).map(CommitSha)
    }

    /// The commit [`Git::save_closed`] saves: the worktree's files as they
    /// stand, on top of its head.
    #[cfg(test)]
    pub(super) fn closed_commit_for_test(&self, repo: &str, ticket: TicketId) -> CommitSha {
        let worktree = self.located(&repo_path(repo).unwrap(), ticket);
        self.closed_commit(&worktree, ticket).unwrap()
    }

    pub(super) fn closed_commit(
        &self,
        worktree: &Worktree,
        ticket: TicketId,
    ) -> Result<CommitSha, PortError> {
        let message = format!("yard: {ticket} as it stood when it was closed");
        self.snapshot(&worktree.path, &message)
    }

    /// Prepare a close without moving the worktree. Main's workflow files replace
    /// only files unchanged by the ticket since its merge base.
    pub(super) fn prepare_closed(
        &self,
        worktree: &Worktree,
        ticket: TicketId,
        snapshot: &CommitSha,
    ) -> Result<Option<CommitSha>, PortError> {
        let path = &worktree.path;
        let _clone = self.lock_clone_of(worktree)?;
        self.git(path, &["fetch", "--quiet", REMOTE, &self.main])?;
        let main = format!("refs/remotes/{REMOTE}/{}", self.main);
        let result = self.run(path, &["merge-base", &snapshot.0, &main])?;
        if !result.success {
            return if result.code == Some(1) {
                Ok(Some(snapshot.clone()))
            } else {
                Err(result.failure(&["merge-base", &snapshot.0, &main]))
            };
        }
        let base = result.stdout.trim();
        let tree = self.git(path, &["rev-parse", &format!("{}^{{tree}}", snapshot.0)])?;
        let base_tree = self.git(path, &["rev-parse", &format!("{base}^{{tree}}")])?;
        if tree == base_tree {
            return Ok(None);
        }
        let head_files = self.workflow_entries(path, &snapshot.0)?;
        let base_files = self.workflow_entries(path, base)?;
        let main_files = self.workflow_entries(path, &main)?;
        let mut paths: Vec<_> = head_files
            .keys()
            .chain(base_files.keys())
            .chain(main_files.keys())
            .collect();
        paths.sort();
        paths.dedup();
        let changed: Vec<_> = paths
            .into_iter()
            .filter(|file| {
                head_files.get(*file) == base_files.get(*file)
                    && head_files.get(*file) != main_files.get(*file)
            })
            .collect();
        if changed.is_empty() {
            return Ok(Some(snapshot.clone()));
        }
        let dir = PathBuf::from(self.git(path, &["rev-parse", "--absolute-git-dir"])?);
        let index = dir.join("yard-closed-index");
        let _ = fs::remove_file(&index);
        let env = [("GIT_INDEX_FILE", index.as_os_str())];
        let made = (|| {
            self.git_env(path, &["read-tree", &snapshot.0], &env)?;
            for file in changed {
                self.git_env(path, &["update-index", "--force-remove", "--", file], &env)?;
                if main_files.contains_key(file) {
                    let listed = self.git(path, &["ls-tree", "-z", &main, "--", file])?;
                    let (meta, _) = listed
                        .split_once('\t')
                        .ok_or_else(|| failed("cannot read main workflow entry".to_string()))?;
                    let mut parts = meta.split_whitespace();
                    let mode = parts
                        .next()
                        .ok_or_else(|| failed("missing workflow mode".to_string()))?;
                    let _kind = parts.next();
                    let object = parts
                        .next()
                        .ok_or_else(|| failed("missing workflow object".to_string()))?;
                    self.git_env(
                        path,
                        &["update-index", "--add", "--cacheinfo", mode, object, file],
                        &env,
                    )?;
                }
            }
            let tree = self.git_env(path, &["write-tree"], &env)?;
            let message = format!("yard: {ticket} as it stood when it was closed");
            self.git(
                path,
                &[
                    "commit-tree",
                    &tree,
                    "-p",
                    &self.head(path)?.0,
                    "-m",
                    &message,
                ],
            )
            .map(CommitSha)
        })();
        let _ = fs::remove_file(index);
        made.map(Some)
    }

    /// The paths of the uncommitted files in the worktree at `dir`, untracked
    /// ones included and ignored ones left out.
    pub(super) fn uncommitted(&self, dir: &Path) -> Result<Vec<String>, PortError> {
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
    pub(super) fn snapshot(&self, dir: &Path, message: &str) -> Result<CommitSha, PortError> {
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

    pub(super) fn head(&self, dir: &Path) -> Result<CommitSha, PortError> {
        self.git(dir, &["rev-parse", "HEAD"]).map(CommitSha)
    }

    /// Whether `ancestor` is in the history of `descendant`, with no fetch.
    pub(super) fn contains(
        &self,
        dir: &Path,
        ancestor: &str,
        descendant: &str,
    ) -> Result<bool, PortError> {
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

    /// Check the trailing index checksum, which `ls-files` may not verify.
    /// Git permits an all-zero checksum when index.skipHash is enabled.
    fn index_checksum_valid(&self, path: &Path, index: &Path) -> Result<bool, PortError> {
        let bytes = match fs::read(index) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(true),
            Err(error) => {
                return Err(failed(format!(
                    "{}: cannot read index: {error}",
                    path.display()
                )));
            }
        };
        let format = self.git(path, &["rev-parse", "--show-object-format=storage"])?;
        let algorithm = match format.as_str() {
            "sha1" => &ring::digest::SHA1_FOR_LEGACY_USE_ONLY,
            "sha256" => &ring::digest::SHA256,
            _ => {
                return Err(failed(format!(
                    "{}: unknown Git object format {format}",
                    path.display()
                )));
            }
        };
        let Some(split) = bytes.len().checked_sub(algorithm.output_len()) else {
            return Ok(false);
        };
        let (body, checksum) = bytes.split_at(split);
        // Even when Git omits the checksum, every entry has a fixed stat
        // block, object id, flags and at least two bytes for its name.
        // This catches a truncated index whose tail happens to be all zero.
        let Some(header) = body.get(..12) else {
            return Ok(false);
        };
        let entries = u32::from_be_bytes([header[8], header[9], header[10], header[11]]) as usize;
        let entry_min = 44 + algorithm.output_len();
        let Some(minimum) = entries
            .checked_mul(entry_min)
            .and_then(|size| size.checked_add(12))
        else {
            return Ok(false);
        };
        if body.len() < minimum {
            return Ok(false);
        }
        Ok(checksum.iter().all(|byte| *byte == 0)
            || ring::digest::digest(algorithm, body).as_ref() == checksum)
    }

    /// Repair a corrupt lane index when Git reports an index format error or
    /// its checksum does not match. Keep the original under a unique name.
    pub(super) fn repair_index(&self, path: &Path) -> Result<(), PortError> {
        let args = ["ls-files", "--stage"];
        let output = self.run(path, &args)?;
        let index = self.git(
            path,
            &["rev-parse", "--path-format=absolute", "--git-path", "index"],
        )?;
        let index = PathBuf::from(index);
        if output.success && self.index_checksum_valid(path, &index)? {
            return Ok(());
        }
        let corrupt = [
            "index file smaller than expected",
            "index file corrupt",
            "bad index file",
            "bad signature",
            "bad index version",
            "unknown index entry format",
        ];
        if !output.success
            && !corrupt
                .iter()
                .any(|message| output.stderr.contains(message))
        {
            return Err(failed(format!(
                "{}: {}",
                path.display(),
                output.failure(&args)
            )));
        }
        let mut n = 0u32;
        let backup = loop {
            let backup = index.with_file_name(format!("index.yard-corrupt-{n}"));
            match fs::hard_link(&index, &backup) {
                Ok(()) => break backup,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    n = n.checked_add(1).ok_or_else(|| {
                        failed(format!(
                            "{}: no index backup name available",
                            path.display()
                        ))
                    })?;
                }
                Err(error) => {
                    return Err(failed(format!(
                        "{}: cannot preserve index: {error}",
                        path.display()
                    )));
                }
            }
        };
        fs::remove_file(&index).map_err(|error| {
            failed(format!(
                "{}: cannot move index aside: {error}",
                path.display()
            ))
        })?;
        if let Err(error) = self.git(path, &["reset", "--quiet", "HEAD"]) {
            // Leave the corrupt index in place for the next attempt, too.
            let _ = fs::remove_file(&index);
            let _ = fs::hard_link(&backup, &index);
            return Err(failed(format!(
                "{}: cannot rebuild index (saved at {}): {error}",
                path.display(),
                backup.display()
            )));
        }
        eprintln!(
            "yard git: rebuilt unreadable index in {}; old index saved at {}",
            path.display(),
            backup.display()
        );
        Ok(())
    }

    /// [`Git::worktree`], and with `restore` false [`Git::fresh_worktree`]:
    /// the ticket's [`wip_ref`] is then never read, so work a move gave up
    /// does not come back.
    pub(super) fn make_worktree(
        &self,
        repo: &str,
        ticket: TicketId,
        restore: bool,
    ) -> Result<Worktree, PortError> {
        let relative = repo_path(repo)?;
        let clone = self.clones.join(&relative);
        let Worktree { path, branch } = self.located(&relative, ticket);

        if path.exists() {
            self.repair_index(&path)?;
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
    pub(super) fn saved_start(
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
    /// that shares its subject: the trailer `save_wip` writes and one
    /// parent, or a marked stopped-merge save with its original main parent.
    pub(super) fn is_save(&self, clone: &Path, commit: &str) -> Result<bool, PortError> {
        let message = self.git(clone, &["log", "-1", "--format=%B", commit])?;
        let parents = self.git(clone, &["log", "-1", "--format=%P", commit])?;
        let count = parents.split_whitespace().count();
        Ok(message.lines().next() == Some(WIP_SUBJECT)
            && message.lines().any(|line| line == WIP_TRAILER)
            && count == 1)
    }

    /// Removes a restore a crash cut short at `staging` ([`restoring`]): its
    /// files are only half laid, and the saved work is read again.
    pub(super) fn clear_staging(&self, clone: &Path, staging: &Path) -> Result<(), PortError> {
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
    pub(super) fn kept_save(&self, path: &Path) -> Result<PathBuf, PortError> {
        let dir = self.git(path, &["rev-parse", "--absolute-git-dir"])?;
        Ok(PathBuf::from(dir).join(KEPT_SAVE))
    }

    /// The save the worktree at `path` keeps aside for its next job, with the
    /// file that holds it. A file that cannot be read is an error, never "no
    /// save": the job would start without the work and a later save would
    /// replace the ref that still holds it.
    pub(super) fn pending_save(&self, path: &Path) -> Result<Option<(PathBuf, String)>, PortError> {
        let kept = self.kept_save(path)?;
        match fs::read_to_string(&kept) {
            Ok(save) => Ok(Some((kept, save.trim().to_string()))),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(failed(format!("{}: {error}", kept.display()))),
        }
    }

    /// The blob `spec` names, or none when it names nothing.
    pub(super) fn blob_named(&self, dir: &Path, spec: &str) -> Result<Option<String>, PortError> {
        let output = self.run(dir, &["rev-parse", "--verify", "--quiet", spec])?;
        Ok(output.success.then(|| output.stdout.trim().to_string()))
    }

    /// Whether `path` is taken in any of the trees `at`: by a file or a
    /// directory there, or because a directory above it is a file.
    fn occupied(&self, dir: &Path, at: &[&str], path: &str) -> Result<bool, PortError> {
        let mut prefix = String::new();
        for part in path.split('/') {
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(part);
            for tree in at {
                let kind = self.run(dir, &["cat-file", "-t", &format!("{tree}:{prefix}")])?;
                // The path itself is taken by anything; a directory above it
                // is no collision, a file there is.
                let last = prefix.len() == path.len();
                if kind.success && (last || kind.stdout.trim() == "blob") {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    /// Lays `tree` over an unfinished merge without touching its index.
    /// For a marked save, `tree` already carries just the job's own work onto
    /// the new AUTO_MERGE, with raw saved bytes beside overlapping conflicts.
    /// Older saves use the conservative rule: paths the merge touched keep
    /// its bytes and take the saved bytes beside them unless identical.
    pub(super) fn lay_beside_merge(
        &self,
        dir: &Path,
        tree: &str,
        save: &str,
    ) -> Result<(), PortError> {
        // Marked saves already merged only the job's changes onto AUTO_MERGE.
        // Write those files in place while leaving the repair's index alone.
        if self.saved_baseline(dir, save)?.is_some() {
            let listed = self.git(
                dir,
                &[
                    "diff-tree",
                    "-r",
                    "--no-renames",
                    "--name-status",
                    "-z",
                    "AUTO_MERGE",
                    tree,
                ],
            )?;
            let mut fields = listed.split('\0');
            while let (Some(status), Some(path)) = (fields.next(), fields.next()) {
                if status.starts_with('D') {
                    match fs::remove_file(dir.join(path)) {
                        Ok(()) => {}
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                        Err(e) => return Err(failed(e.to_string())),
                    }
                } else if !path.is_empty() {
                    self.git(
                        dir,
                        &[
                            "restore",
                            &format!("--source={tree}"),
                            "--worktree",
                            "--",
                            path,
                        ],
                    )?;
                }
            }
            return Ok(());
        }

        let listed = self.git(
            dir,
            &[
                "diff-tree",
                "-r",
                "--no-renames",
                "--name-status",
                "-z",
                "HEAD",
                tree,
            ],
        )?;
        let mut fields = listed.split('\0');
        let mut changes = Vec::new();
        while let (Some(status), Some(path)) = (fields.next(), fields.next()) {
            if !status.is_empty() && !path.is_empty() {
                changes.push((status.to_string(), path.to_string()));
            }
        }
        let git_dir = PathBuf::from(self.git(dir, &["rev-parse", "--absolute-git-dir"])?);
        let index = git_dir.join("yard-merge-index");
        let _ = fs::remove_file(&index);
        let env = [("GIT_INDEX_FILE", index.as_os_str())];
        let mut beside: Vec<(String, String)> = Vec::new();
        for (status, path) in &changes {
            let touched = !self
                .git(
                    dir,
                    &["status", "--porcelain", "--untracked-files=all", "--", path],
                )?
                .is_empty();
            match (status.starts_with('D'), touched) {
                (true, false) => {
                    let file = dir.join(path);
                    fs::remove_file(&file)
                        .map_err(|error| failed(format!("{}: {error}", file.display())))?;
                }
                (false, false) => {
                    let source = format!("--source={tree}");
                    self.git(dir, &["restore", &source, "--worktree", "--", path])?;
                }
                (true, true) if fs::symlink_metadata(dir.join(path)).is_err() => {}
                (true, true) => {
                    let note = self.deleted_note(dir)?;
                    let name = self.beside_name(
                        dir,
                        &["HEAD"],
                        &beside,
                        path,
                        ".yard-saved-deleted",
                        true,
                    )?;
                    beside.push((name, note));
                }
                (false, true) => {
                    let blob = self.git(dir, &["rev-parse", &format!("{tree}:{path}")])?;
                    let is_file = fs::symlink_metadata(dir.join(path)).is_ok_and(|at| at.is_file());
                    if is_file && self.git(dir, &["hash-object", "--", path])? == blob {
                        continue;
                    }
                    let name =
                        self.beside_name(dir, &["HEAD", tree], &beside, path, ".yard-saved", true)?;
                    beside.push((name, blob));
                }
            }
        }
        let made: Result<(), PortError> = (|| {
            for (name, blob) in &beside {
                let entry = format!("100644,{blob},{name}");
                self.git_env(dir, &["update-index", "--add", "--cacheinfo", &entry], &env)?;
                self.git_env(dir, &["checkout-index", "--", name], &env)?;
            }
            Ok(())
        })();
        let _ = fs::remove_file(&index);
        made?;
        self.record_beside(dir, &beside)
    }

    /// A name for a kept file. Workflow sidecars live outside the workflows
    /// directory, so saving them does not require workflow-write permission.
    /// Numbered alternatives avoid files and directories already in use.
    pub(super) fn beside_name(
        &self,
        dir: &Path,
        at: &[&str],
        taken: &[(String, String)],
        path: &str,
        suffix: &str,
        worktree: bool,
    ) -> Result<String, PortError> {
        let mut n = 0;
        loop {
            let name = if let Some(workflow) = path.strip_prefix(".github/workflows/") {
                let numbered = if n == 0 {
                    String::new()
                } else {
                    format!(".{n}")
                };
                format!(".github/yard-saved-workflows{numbered}/{workflow}{suffix}")
            } else {
                match n {
                    0 => format!("{path}{suffix}"),
                    _ => format!("{path}{suffix}.{n}"),
                }
            };
            if !taken.iter().any(|(taken, _)| {
                *taken == name
                    || taken
                        .strip_prefix(&name)
                        .is_some_and(|rest| rest.starts_with('/'))
                    || name
                        .strip_prefix(taken)
                        .is_some_and(|rest| rest.starts_with('/'))
            }) && !self.occupied(dir, at, &name)?
                && !(worktree && Self::worktree_occupied(dir, &name)?)
            {
                return Ok(name);
            }
            n += 1;
        }
    }

    /// A merge can put paths in the worktree that neither tree contains.
    fn worktree_occupied(dir: &Path, path: &str) -> Result<bool, PortError> {
        let mut prefix = dir.to_path_buf();
        let mut parts = path.split('/').peekable();
        while let Some(part) = parts.next() {
            prefix.push(part);
            match fs::symlink_metadata(&prefix) {
                Ok(metadata) if parts.peek().is_none() || !metadata.is_dir() => return Ok(true),
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
                Err(error) => return Err(failed(format!("{}: {error}", prefix.display()))),
            }
        }
        Ok(false)
    }

    /// The blob of the note kept where the save deleted a file that the head
    /// changed.
    pub(super) fn deleted_note(&self, dir: &Path) -> Result<String, PortError> {
        let git_dir = PathBuf::from(self.git(dir, &["rev-parse", "--absolute-git-dir"])?);
        let file = git_dir.join("yard-saved-note");
        fs::write(
            &file,
            "The saved work deleted the file this one is named for, and the branch changed it,\nso the file was kept. Delete it if the deletion still stands.\n",
        )
        .map_err(|error| failed(format!("{}: {error}", file.display())))?;
        let made = self.git(dir, &["hash-object", "-w", &file.to_string_lossy()]);
        let _ = fs::remove_file(&file);
        made
    }

    /// The job's change in `save`, merged onto `onto`. A marked merge save
    /// uses its rebuilt automatic merge as base; older saves use their parent.
    /// During an unfinished merge, conflicts keep `onto`'s bytes with the
    /// save's raw bytes beside them, never nested markers. Otherwise text
    /// conflicts get markers; a file git cannot mark keeps `onto`'s bytes
    /// with the save's beside them, so no saved work is dropped silently.
    pub(super) fn merge_save(
        &self,
        dir: &Path,
        onto: &str,
        save: &str,
    ) -> Result<String, PortError> {
        self.import_beside(dir, save)?;
        let baseline = self.saved_baseline(dir, save)?;
        let base_commit = baseline
            .as_ref()
            .map(|tree| self.tree_commit(dir, tree))
            .transpose()?;
        let base = format!(
            "--merge-base={}",
            base_commit.unwrap_or_else(|| format!("{save}^"))
        );
        let merging = baseline.is_some() && self.blob_named(dir, "MERGE_HEAD")?.is_some();
        let args = [
            "-c",
            "merge.conflictStyle=merge",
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
        let mut beside: Vec<(String, String)> = Vec::new();
        for path in fields.take_while(|path| !path.is_empty()) {
            let merged = self.blob_named(dir, &format!("{tree}:{path}"))?;
            let saved = self.blob_named(dir, &format!("{save}:{path}"))?;
            // Git writes markers into a text conflict, and the file then
            // differs from both sides. A file that kept `onto`'s bytes while
            // the save's differ was one git could not mark; so is a file the
            // save deleted and `onto` changed (a modify/delete conflict).
            let kept_onto = self.blob_named(dir, &format!("{onto}:{path}"))? == merged;
            if !merging && (!kept_onto || merged.is_none() || saved == merged) {
                continue;
            }
            let (suffix, blob) = match saved {
                Some(saved) => (".yard-saved", saved),
                None => (".yard-saved-deleted", self.deleted_note(dir)?),
            };
            let target =
                self.beside_name(dir, &[&tree, onto, save], &beside, path, suffix, false)?;
            beside.push((target, blob));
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
                if merging {
                    // Conflicts keep the new merge's bytes, never nested markers.
                    let output = self.run(dir, &args)?;
                    for path in output
                        .stdout
                        .split('\0')
                        .skip(1)
                        .take_while(|p| !p.is_empty())
                    {
                        if let Some(blob) = self.blob_named(dir, &format!("{onto}:{path}"))? {
                            let mode = self.git(dir, &["ls-tree", onto, "--", path])?;
                            let mode = mode.split_whitespace().next().unwrap_or("100644");
                            let entry = format!("{mode},{blob},{path}");
                            self.git_env(
                                dir,
                                &["update-index", "--add", "--cacheinfo", &entry],
                                &env,
                            )?;
                        } else {
                            self.git_env(
                                dir,
                                &["update-index", "--force-remove", "--", path],
                                &env,
                            )?;
                        }
                    }
                }
                self.git_env(dir, &["write-tree"], &env)
            });
        let _ = fs::remove_file(&index);
        let made = made?;
        self.record_beside(dir, &beside)?;
        Ok(made)
    }

    /// Lays the files saved in `files` over the worktree at `dir` as
    /// uncommitted changes, then moves it to `path`: the worktree takes the
    /// saved tree, and the index goes back to the head.
    pub(super) fn lay_over(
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
    pub(super) fn move_into_place(
        &self,
        clone: &Path,
        dir: &Path,
        path: &Path,
    ) -> Result<(), PortError> {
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
    pub(super) fn upstream(&self, dir: &Path, local: &str) -> Result<String, PortError> {
        Ok(self
            .tracked(dir, local)?
            .unwrap_or_else(|| local.to_string()))
    }

    /// The remote branch the local branch `local` tracks, if any.
    pub(super) fn tracked(&self, dir: &Path, local: &str) -> Result<Option<String>, PortError> {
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
    pub(super) fn workflow_files_at(
        &self,
        worktree: &Worktree,
        head: &CommitSha,
        against: Option<&str>,
    ) -> Result<WorkflowFiles, PortError> {
        let path = &worktree.path;
        let remote = {
            // The fetch writes the shared `origin/<branch>` ref: queue behind other lanes.
            // Lane callers use their worktree; handoffs read yardd's clone
            // directly, even after the lane worktree has gone.
            let _clone = match path.strip_prefix(&self.clones) {
                Ok(relative) => self.lock_clone(relative)?,
                Err(_) => self.lock_clone_of(worktree)?,
            };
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
        // The files the branch never touched that main changed after it
        // forked: the head's blob is the merge-base's and not main's tip's
        // (t-1170). GitHub refuses to create a branch so behind without
        // `workflows`, though the branch edits none of them.
        let behind = match &base {
            Some(_) => {
                let tip = self.workflow_blobs(path, &main)?;
                let mut files: Vec<&String> = sides[0].keys().chain(sides[2].keys()).collect();
                files.extend(tip.keys());
                files.sort();
                files.dedup();
                files
                    .into_iter()
                    .filter(|file| {
                        sides[0].get(*file) == sides[2].get(*file)
                            && sides[0].get(*file) != tip.get(*file)
                    })
                    .cloned()
                    .collect()
            }
            None => Vec::new(),
        };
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
            behind,
        })
    }

    /// Each file under `.github/workflows/` at `commit`, by path, with its
    /// blob id.
    /// Workflow entries include mode so a ticket's mode-only change is never
    /// overwritten when preparing a close.
    fn workflow_entries(
        &self,
        dir: &Path,
        commit: &str,
    ) -> Result<std::collections::BTreeMap<String, String>, PortError> {
        let args = ["ls-tree", "-r", "-z", commit, "--", ".github/workflows/"];
        let output = self.run(dir, &args)?;
        if !output.success {
            return Err(output.failure(&args));
        }
        Ok(output
            .stdout
            .split('\0')
            .filter_map(|entry| {
                let (meta, path) = entry.split_once('\t')?;
                Some((path.to_string(), meta.to_string()))
            })
            .collect())
    }

    pub(super) fn workflow_blobs(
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
    pub(super) fn file_at(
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

    /// Each regular file (mode 100644 or 100755) directly in directory `dir`
    /// at `rev`, as its name and its text, in name order; none when `rev`
    /// has no such directory.
    pub(super) fn files_in(
        &self,
        worktree: &Worktree,
        rev: &str,
        dir: &str,
    ) -> Result<Vec<DirFile>, PortError> {
        let dir = git_path(dir);
        if dir.is_empty() {
            return Ok(Vec::new());
        }
        let under = format!("{dir}/");
        let listed = self.git(
            &worktree.path,
            &["ls-tree", "-z", rev, "--", under.as_str()],
        )?;
        let mut files = Vec::new();
        for entry in listed.split('\0') {
            let Some((meta, path)) = entry.split_once('\t') else {
                continue;
            };
            let mut meta = meta.split(' ');
            let (Some(mode), Some("blob"), Some(object)) = (meta.next(), meta.next(), meta.next())
            else {
                continue;
            };
            let Some(name) = path.strip_prefix(under.as_str()) else {
                continue;
            };
            if matches!(mode, "100644" | "100755") && !name.contains('/') {
                files.push((name.to_string(), self.blob(&worktree.path, object)?));
            }
        }
        Ok(files)
    }

    /// The text of blob `object`, as stored.
    pub(super) fn blob(&self, dir: &Path, object: &str) -> Result<String, PortError> {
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
    pub(super) fn saved_or_branch(
        &self,
        dir: &Path,
        branch: &str,
        saved: &str,
    ) -> Result<String, PortError> {
        Ok(match self.contains(dir, branch, saved)? {
            true => saved.to_string(),
            false => branch.to_string(),
        })
    }

    /// Whether `reference` names a commit in the repo at `dir`.
    pub(super) fn exists(&self, dir: &Path, reference: &str) -> Result<bool, PortError> {
        let commit = format!("{reference}^{{commit}}");
        Ok(self
            .run(dir, &["rev-parse", "--verify", "--quiet", &commit])?
            .success)
    }
}

/// Wait for `child` to end, up to `timeout`: its status, or `None` when it
/// still runs at `timeout`, unreaped so the caller can kill it. A thread
/// blocks in `waitid` with `WNOWAIT`, which sees the exit without reaping,
/// so the caller learns of it at once instead of at its next poll, and the
/// pid stays the child's until the caller's own `wait`: a kill after the
/// timeout can never reach a process that took the pid over.
pub(super) fn wait_within(
    child: &mut std::process::Child,
    timeout: Duration,
) -> std::io::Result<Option<std::process::ExitStatus>> {
    let pid = child.id() as libc::id_t;
    let (ended, exited) = std::sync::mpsc::channel();
    thread::spawn(move || {
        loop {
            // SAFETY: waitid writes only into `info`, which lives on this
            // thread's stack for the call.
            let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
            let options = libc::WEXITED | libc::WNOWAIT;
            let result = unsafe { libc::waitid(libc::P_PID, pid, &mut info, options) };
            if result == -1
                && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted
            {
                continue;
            }
            // Ended, or already reaped by the caller after a timeout.
            let _ = ended.send(());
            return;
        }
    });
    match exited.recv_timeout(timeout) {
        Ok(()) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => child.wait().map(Some),
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => child.try_wait(),
    }
}

fn write(file: &Path, text: &str) -> Result<(), PortError> {
    fs::write(file, text).map_err(|error| failed(format!("{}: {error}", file.display())))
}

fn remove(file: &Path) -> Result<(), PortError> {
    fs::remove_file(file).map_err(|error| failed(format!("{}: {error}", file.display())))
}
