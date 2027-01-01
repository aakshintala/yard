//! The live runner's own steps: lane tokens, job dirs and inputs, the
//! commands that start supervisors, waiting on them, and a check's rerun
//! and base runs.

use crate::ports::github::redact::KnownConfig;

use super::*;

/// `path` with the directory of `yard`, the build this process runs, put
/// first (and dropped from later in it), so a job's plain `yard` is that
/// build and not an older one the configured `PATH` finds first (t-1105).
/// A `yard` with no directory leaves `path` as it is.
pub(super) fn yard_first(yard: &Path, path: &std::ffi::OsStr) -> OsString {
    let Some(dir) = yard.parent().filter(|dir| !dir.as_os_str().is_empty()) else {
        return path.to_os_string();
    };
    let rest = std::env::split_paths(path).filter(|entry| entry != dir);
    std::env::join_paths(std::iter::once(dir.to_path_buf()).chain(rest))
        .unwrap_or_else(|_| path.to_os_string())
}

impl LiveJobRunner {
    pub(crate) fn output_secrets(&self) -> Vec<String> {
        let secrets = self
            .config
            .credential_config
            .as_deref()
            .and_then(|path| crate::config::Config::load(path).ok())
            .map(|config| crate::ports::github::redact::Known::from_config(&config).into_secrets())
            .unwrap_or_default();
        self.with_output_secrets(secrets)
    }

    /// Recovery must not use an incomplete current credential inventory.
    pub(crate) fn output_secrets_checked(&self) -> Result<Vec<String>, ()> {
        let secrets = match self.config.credential_config.as_deref() {
            Some(path) => {
                let config = crate::config::Config::load(path).map_err(|_| ())?;
                crate::ports::github::redact::Known::from_config(&config).into_secrets()
            }
            None => Vec::new(),
        };
        Ok(self.with_output_secrets(secrets))
    }

    fn with_output_secrets(&self, mut secrets: Vec<String>) -> Vec<String> {
        secrets.extend(self.config.token.iter().cloned());
        secrets.extend(self.sign_in.iter().cloned());
        let env: Vec<_> = check_env_values_from(
            self.config.check_env.iter().map(String::as_str),
            &self.config.path,
            self.own_env,
        )
        .into_iter()
        .filter_map(|(name, value)| Some((name, value.into_string().ok()?)))
        .collect();
        secrets.extend(crate::session_log::secret_values(
            env.iter().map(|(name, value)| (*name, value.as_str())),
        ));
        secrets
    }

    pub fn new(mut config: LiveConfig) -> LiveJobRunner {
        let mut git = LiveGit::new(config.clones.clone(), config.worktrees.clone());
        let yard = crate::ports::git::live::cli_binary(&config.yard);
        config.path = yard_first(&yard, &config.path);
        git.yard = Some(yard);
        git.credential_config = config.credential_config.clone();
        git.credential_socket = config.own_uid_sends;
        git.url = config.url.clone();
        git.token = config.token.clone();
        LiveJobRunner {
            test_threads: config.test_threads,
            config: Arc::new(config),
            git,
            tokens: Tokens::default(),
            base_runs: BaseRuns::default(),
            output_roots: LOCAL_OUTPUT_ROOTS.clone(),
            through_tool: false,
            send_mid_run: true,
            build_threads: None,
            sccache_wait: super::sccache::START_WAIT,
            #[cfg(test)]
            sample_every: None,
            #[cfg(test)]
            parent_env: Vec::new(),
            sign_in: None,
            own_env: super::process_env,
        }
    }

    /// This runner with the Claude token its jobs sign in with, for a role's
    /// account on a target machine (role-machines.md section 4).
    pub(crate) fn with_sign_in(mut self, token: Option<String>) -> LiveJobRunner {
        self.sign_in = token;
        self
    }

    /// This runner with `lookup` as the worker's own environment for a model
    /// job's bare `check_env` entries.
    #[cfg(test)]
    pub(crate) fn with_own_env(mut self, lookup: fn(&str) -> Option<OsString>) -> LiveJobRunner {
        self.own_env = lookup;
        self
    }

    /// This runner with `wait` as the limit on each detached sccache
    /// command before a job: a test's hung probe ends sooner, and a test on a
    /// loaded machine gives its probe longer.
    #[cfg(test)]
    pub(crate) fn with_sccache_wait(mut self, wait: Duration) -> LiveJobRunner {
        self.sccache_wait = wait;
        self
    }

    /// This runner with its supervisors sampling a build's memory every
    /// `every` rather than every second.
    #[cfg(test)]
    pub(crate) fn with_sample_every(mut self, every: Duration) -> LiveJobRunner {
        self.sample_every = Some(every);
        self
    }

    /// This runner with `[hosts.<name>] build_threads` as given, for a host
    /// that runs in `yardd` (repos.md, Amendment 2026-12-12).
    pub(crate) fn with_build_threads(mut self, build_threads: Option<u32>) -> LiveJobRunner {
        self.build_threads = build_threads;
        self
    }

    /// This runner with `[hosts.<name>] send_mid_run` as given: false
    /// answers every `send` `ended` (`docs/design/harness.md` section 2).
    pub(crate) fn with_send_mid_run(mut self, send_mid_run: bool) -> LiveJobRunner {
        self.send_mid_run = send_mid_run;
        self
    }

    /// This runner with `[hosts.<name>] test_threads` as given, for a host
    /// that runs in `yardd` (worker.md section 6c).
    pub(crate) fn with_test_threads(mut self, test_threads: u32) -> LiveJobRunner {
        self.test_threads = test_threads;
        self
    }

    /// This runner for `yardd`: its jobs end through `yard job end`.
    pub(crate) fn through_tool(mut self) -> LiveJobRunner {
        self.through_tool = true;
        self
    }

    /// This runner sharing `tokens` with others, so a runner made to wait on a
    /// check finds the token the one that launched it was given.
    /// Share output identities among the worker's per-call runners.
    pub(crate) fn with_output_roots(mut self, roots: OutputRoots) -> LiveJobRunner {
        self.output_roots = roots;
        self
    }

    /// This runner sharing `base_runs` with others, as
    /// [`Self::with_tokens`] does tokens.
    pub(crate) fn with_base_runs(mut self, base_runs: BaseRuns) -> LiveJobRunner {
        self.base_runs = base_runs;
        self
    }

    pub(crate) fn with_tokens(mut self, tokens: Tokens) -> LiveJobRunner {
        self.tokens = tokens;
        self
    }

    /// `command` with `YARD_TOKEN` set to `token`, or removed when there is
    /// none, so a `check_env` that names it passes on nothing of yardd's.
    /// With a token, [`Self::reach_as_lane`] too.
    pub(super) fn with_lane_token(
        &self,
        mut command: Command,
        token: Option<&LaneToken>,
    ) -> Result<Command, PortError> {
        match token {
            Some(token) => {
                command.env("YARD_TOKEN", &token.0);
                self.reach_as_lane(&mut command)?;
            }
            None => {
                command.env_remove("YARD_TOKEN");
            }
        };
        Ok(command)
    }

    /// Point a job that carries a lane token at `yardd`'s network API
    /// (`YARD_URL`, no `YARD_CONFIG`), so its `yard` reaches `yardd` as the
    /// lane whatever `yardd`'s own environment holds. With no address in
    /// the config this fails with the reason, and the job does not start.
    pub(super) fn reach_as_lane(&self, command: &mut Command) -> Result<(), PortError> {
        if let Some(url) = self.api_url()? {
            reach_at(command, url);
        }
        Ok(())
    }

    /// The network API address a lane job gets: `None` on a worker, an
    /// error when `yardd`'s config gives none.
    pub(super) fn api_url(&self) -> Result<Option<&str>, PortError> {
        match &self.config.api_url {
            None => Ok(None),
            Some(Ok(url)) => Ok(Some(url)),
            Some(Err(why)) => Err(failed(why.clone())),
        }
    }

    pub(super) fn forget_token(&self, key: &str) {
        let mut tokens = self.tokens.lock().unwrap_or_else(PoisonError::into_inner);
        tokens.remove(key);
    }

    /// The git adapter as lane `key`'s: with the token its check was
    /// launched with, which this runner keeps for the check's base run. A
    /// runner rebuilt to wait on the check has none of its own.
    pub(super) fn git_for(&self, key: &str) -> LiveGit {
        let mut git = self.git.clone();
        if let Some(token) = self.lane_token(key) {
            git.token = Some(token.0);
        }
        git
    }

    /// Whether the job under `key` was launched with a lane token this
    /// runner no longer holds: it restarted since, and tokens are never on
    /// disk.
    pub(super) fn lost_token(&self, key: &str) -> bool {
        self.dir(key).join(TOKENED).exists() && self.lane_token(key).is_none()
    }

    pub(super) fn lane_token(&self, key: &str) -> Option<LaneToken> {
        let tokens = self.tokens.lock().unwrap_or_else(PoisonError::into_inner);
        tokens.get(key).cloned()
    }

    /// The root of the job dirs.
    pub(crate) fn state(&self) -> &Path {
        &self.config.state
    }

    /// The config file this runner's own process was started with.
    pub(crate) fn config_file(&self) -> Option<&Path> {
        self.config.credential_config.as_deref()
    }

    /// The `PATH` model jobs and the check run with.
    #[cfg(test)]
    pub(crate) fn path(&self) -> &std::ffi::OsStr {
        &self.config.path
    }

    pub(super) fn dir(&self, key: &str) -> PathBuf {
        self.config.state.join(key)
    }

    pub(super) fn kind(&self, key: &str) -> Result<JobKind, PortError> {
        let path = self.dir(key).join("kind");
        let text = read(&path)?.ok_or_else(|| failed(format!("no job under key {key}")))?;
        serde_json::from_value(Value::String(text.trim().to_string()))
            .map_err(|_| failed(format!("{}: not a job kind: {text}", path.display())))
    }

    /// The kind of the job under `key`, `None` when its dir is gone, even if
    /// it went after the read began (t-888).
    pub(super) fn kind_if_present(&self, key: &str) -> Result<Option<JobKind>, PortError> {
        match self.kind(key) {
            Ok(kind) => Ok(Some(kind)),
            Err(_) if !self.dir(key).is_dir() => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// The pick over the list of `spec`'s kind at its tier. `None` for a
    /// kind with no list.
    pub(super) fn pick_entry(&self, spec: &JobSpec) -> Option<Pick> {
        self.pick_refusing(spec, &self.config.harness.refuse)
    }

    /// The pick as on a host that refuses the harnesses `refused`: an entry
    /// whose harness it refuses is passed over, with that reason.
    pub(crate) fn pick_refusing(&self, spec: &JobSpec, refused: &[String]) -> Option<Pick> {
        // A pipeline node's `models` names the step whose list the job walks.
        let key = spec.models.unwrap_or(spec.kind);
        let lists = |tier| self.config.models.get(&(key, tier)).map(Vec::as_slice);
        let (mut list, spec) = super::super::pin::walked(spec, lists)?;
        // Marks follow the same mapping as the order that launches the job,
        // even when an entry carries an obsolete explicit harness label.
        for entry in list.to_mut() {
            entry.harness = self
                .config
                .harness
                .serving(&entry.model)
                .map(|harness| harness.name);
        }
        // The fallback is the configured list's last entry, whatever a pin
        // reduced the walked list to.
        let fallback = lists(spec.tier)
            .and_then(|full| full.last())
            .map(Model::name);
        let mut pick = pick_refused_with(&list, &spec, fallback, |entry| {
            let harness = self.config.harness.serving(&entry.model)?;
            refused.contains(&harness.name).then_some(harness.name)
        });
        // The job's row names the harness its order will pick from the
        // moment its model is recorded, so a job ended before its runner
        // reports still says which harness it was for (t-932).
        if let Some(chosen) = pick.chosen.as_mut() {
            chosen.harness = self
                .config
                .harness
                .serving(&chosen.model)
                .map(|order| order.name);
        }
        Some(pick)
    }

    /// The `--model` argument for `spec`'s job: the picked entry, or why
    /// none may run.
    pub(super) fn model(&self, spec: &JobSpec, refused: &[String]) -> Result<String, PortError> {
        let (kind, tier) = (spec.kind, spec.tier);
        match self.pick_refusing(spec, refused) {
            None => Err(failed(format!(
                "no model configured for {kind} jobs at tier {tier}"
            ))),
            Some(Pick {
                chosen: Some(entry),
                ..
            }) => Ok(entry.model),
            Some(Pick { skipped, .. }) => Err(failed(unusable(kind, tier, &skipped))),
        }
    }

    /// Write the job's inputs once: into a temp dir beside the job dir,
    /// renamed into place whole. When another runner's rename got there
    /// first, its inputs stand and this one's are dropped.
    #[cfg(test)]
    pub(super) fn write_inputs(&self, key: &str, spec: &JobSpec) -> Result<(), PortError> {
        let order = self.prepare(spec)?;
        self.write_order(key, &order)
    }

    pub(super) fn write_order(&self, key: &str, order: &Order) -> Result<(), PortError> {
        self.write_dir(key, |temp| fill_inputs(temp, &self.dir(key), order))
    }

    /// Write a job dir once: `fill` writes its files into a new temp dir
    /// beside it, which is renamed into place whole.
    pub(super) fn write_dir(
        &self,
        key: &str,
        fill: impl FnOnce(&Path) -> Result<(), PortError>,
    ) -> Result<(), PortError> {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let state = &self.config.state;
        fs::create_dir_all(state).map_err(io_failed(state))?;
        // Keys hold no `.`, so this never names a job dir.
        let n = COUNT.fetch_add(1, Ordering::Relaxed);
        let temp = state.join(format!(".{key}.{}.{n}.tmp", std::process::id()));
        let written = fs::create_dir(&temp)
            .map_err(io_failed(&temp))
            .and_then(|()| fill(&temp));
        let dir = self.dir(key);
        let renamed = written.and_then(|()| match fs::rename(&temp, &dir) {
            Err(_) if dir.join("kind").is_file() => Ok(()),
            renamed => renamed.map_err(io_failed(&dir)),
        });
        let _ = supervise::remove_tree(&temp);
        renamed
    }

    /// `yard supervise` for the job dir `dir`, held to the host's lease when
    /// the config names one.
    pub(super) fn supervisor(&self, dir: &Path) -> Command {
        let mut command = supervise::command(&self.config.yard, dir);
        command.arg("--output-secrets-stdin");
        #[cfg(test)]
        if let Some(every) = self.sample_every {
            let ms = every.as_millis().max(1);
            command.arg("--sample-every-ms").arg(ms.to_string());
        }
        if let Some((lease, every)) = &self.config.lease {
            command.arg("--lease").arg(lease);
            if *every != supervise::LEASE_CHECK {
                let ms = every.as_millis().max(1);
                command.arg("--lease-check-ms").arg(ms.to_string());
            }
        }
        command
    }

    /// The supervisor command for a model job: `yard supervise --builtin`,
    /// which starts and holds the order's harness itself.
    pub(super) fn model_command(
        &self,
        kind: JobKind,
        dir: &Path,
        order: &Order,
    ) -> Result<Command, PortError> {
        if order.model.is_none() {
            return Err(failed(format!("the order for a {kind} job names no model")));
        }
        harness_of(order)?;
        let mut command = self.supervisor(dir);
        if let Some(limit) = order.job_timeout_ms {
            command.arg("--job-timeout-ms").arg(limit.to_string());
        }
        // The supervisor reads the order and the resumed job's session from
        // the job dirs itself.
        if let Some(from) = &order.resume {
            self.resumable(from, order)?;
        }
        command.arg("--builtin");
        if self.config.own_uid_sends {
            command.arg("--own-uid-sends");
        }
        if let (Some(sends), Some(key)) = (&self.config.send_dir, dir.file_name()) {
            command.arg("--send-socket").arg(sends.join(key));
        }
        if let Some(uid) = self.config.sender_uid {
            command.arg("--sender-uid").arg(uid.to_string());
        }
        command.env("PATH", &self.config.path);
        if kind == JobKind::Activation {
            let mut git = self.git.clone();
            if self.config.sender_uid.is_some() {
                // A role's own account: its token is taken over the local
                // socket alone (identities.md section 3).
                git.credential_socket = true;
            } else {
                git.credential_config = None;
                git.credential_socket = false;
            }
            for (name, value) in git.env_at(&dir.join("gitconfig"))? {
                match value {
                    Some(value) => command.env(name, value),
                    None => command.env_remove(name),
                };
            }
            // Command-scope entries override even a repo-local helper. Reset
            // the list before adding the activation's helper.
            command.env("GIT_CONFIG_COUNT", "3");
            command.env("GIT_CONFIG_KEY_0", "credential.https://github.com.helper");
            command.env("GIT_CONFIG_VALUE_0", "");
            command.env("GIT_CONFIG_KEY_1", "credential.https://github.com.helper");
            command.env("GIT_CONFIG_VALUE_1", git.credential_helper());
            command.env(
                "GIT_CONFIG_KEY_2",
                "credential.https://github.com.useHttpPath",
            );
            command.env("GIT_CONFIG_VALUE_2", "true");
        } else {
            self.git_env(&mut command)?;
        }
        // As `model_job_env` does for the sccache start: a test's job takes
        // its wrapper from its cargo config or its order, not its caller.
        #[cfg(test)]
        for name in super::sccache::CALLER_WRAPPER_NAMES {
            command.env_remove(name);
        }
        for (name, value) in &order.env {
            command.env(name, value);
        }
        // An activation's limit counts all of its time (D-2137-1).
        match kind {
            JobKind::Activation => command.env_remove(slot_waits::ENV),
            _ => command.env(slot_waits::ENV, dir.join(slot_waits::DIR)),
        };
        if self.config.sender_uid.is_some() {
            let url = self
                .config
                .url
                .as_deref()
                .filter(|url| url.starts_with("unix://"))
                .unwrap_or(super::SOCKET_URL);
            command.env("YARD_URL", url);
        }
        // Fiber lane sessions need their own path even when the host has no
        // TMPDIR. Their namespace is separate from activations' IDs.
        let fiber =
            harness::Driver::named(&harness_of(order)?.name) == Some(harness::Driver::Fiber);
        if kind == JobKind::Activation || fiber {
            let key = dir.file_name().unwrap_or_default().to_string_lossy();
            let tmp = if kind == JobKind::Activation {
                activation_temp_dir(&self.config.check_tmp, &key)
            } else {
                fiber_temp_dir(&self.config.check_tmp, &key)
            };
            command.arg("--tmp").arg(&tmp).env("TMPDIR", &tmp);
        }
        // The host's limit on one `cargo test`, not a default: it is set
        // last, over the order's and the host's own value, unless a
        // `check_env` entry yard was given for the job names the variable
        // (worker.md section 6c).
        if kind != JobKind::Activation {
            if !order.thread_env.is_empty() {
                let entries = order.thread_env.iter().map(String::as_str);
                for (name, value) in
                    super::check_env_values_from(entries, &self.config.path, self.own_env)
                {
                    command.env(name, value);
                }
            } else if self.test_threads > 0 {
                command.env("RUST_TEST_THREADS", self.test_threads.to_string());
            }
        }
        let skills = order.tools.as_ref().map_or(&[][..], |tools| &tools.skills);
        self.tools_env(&mut command, dir, skills);
        // The harness starts from an empty environment: name what was set
        // here, so it is passed on whatever it is called.
        let explicit: Vec<_> = command
            .get_envs()
            .map(|(name, value)| (name.to_owned(), value.map(ToOwned::to_owned)))
            .collect();
        let set: Vec<_> = explicit
            .iter()
            .filter(|(_, value)| value.is_some())
            .filter_map(|(name, _)| name.to_str())
            .collect();
        // The supervisor, too, starts from an empty environment: what it
        // inherits is named, and what was set above is put back on top.
        // Given as inherited, so that only Claude Code's jobs keep it.
        let sign_in = self
            .sign_in
            .as_ref()
            .map(|token| ("CLAUDE_CODE_OAUTH_TOKEN".into(), token.into()));
        let parent = std::env::vars_os().chain(sign_in);
        // A test's made-up variables are put on the command as well, so one
        // that would be inherited shows in the supervisor.
        #[cfg(test)]
        command.envs(self.parent_env.iter().map(|(name, value)| (name, value)));
        #[cfg(test)]
        let parent = parent.chain(
            self.parent_env
                .iter()
                .map(|(name, value)| (name.into(), value.into())),
        );
        let driver = harness::Driver::named(&harness_of(order)?.name);
        let left_out = harness::env::clean_supervisor(driver, &mut command, parent);
        command.env(harness::env::SET_BY_YARD, set.join(","));
        command.env(harness::env::LEFT_OUT, left_out.join(","));
        for (name, value) in explicit {
            match value {
                Some(value) => command.env(name, value),
                None => command.env_remove(name),
            };
        }
        Ok(command)
    }

    /// Point `command` at the tools of the job whose dir is `dir`, when it
    /// has a [`TOOLS_LINK`]: `<link>/bin` first on `PATH`, `YARD_TOOLS` at the
    /// link, no `.pyc` written into the version, and each of `skills` at
    /// `<link>/skills`. Every path goes through the link, so a script a job
    /// runs later finds the version the link names then.
    pub(super) fn tools_env(&self, command: &mut Command, dir: &Path, skills: &[String]) {
        let link = dir.join(TOOLS_LINK);
        if fs::symlink_metadata(&link).is_err() {
            return;
        }
        let paths =
            std::iter::once(link.join("bin")).chain(std::env::split_paths(&self.config.path));
        if let Ok(path) = std::env::join_paths(paths) {
            // The running yard's directory stays first, ahead of the tools'
            // bin, so a stale `yard` there never shadows it (t-1105).
            let path = match &self.git.yard {
                Some(yard) => yard_first(yard, &path),
                None => path,
            };
            command.env("PATH", path);
        }
        command
            .env("YARD_TOOLS", &link)
            .env("PYTHONDONTWRITEBYTECODE", "1");
        for name in skills {
            command.env(name, link.join("skills"));
        }
    }

    /// The supervisor command for a check run in `cwd`: `/bin/sh` with `shell`
    /// as its arguments, a clean environment and a per-job `TMPDIR` the
    /// supervisor makes and removes.
    /// A base run's command: this runner's check settings, under the base
    /// run's own timeout.
    pub(super) fn base_command(
        &self,
        key: &str,
        dir: &Path,
        cwd: &Path,
        shell: &[String],
        check: &CheckOrder,
    ) -> Result<Command, PortError> {
        let mut order = check.clone();
        order.check_timeout_ms = order.base_timeout_ms.unwrap_or(order.check_timeout_ms);
        self.check_command_for(key, dir, cwd, shell, &order)
    }

    pub(super) fn check_command_for(
        &self,
        key: &str,
        dir: &Path,
        cwd: &Path,
        shell: &[String],
        check: &CheckOrder,
    ) -> Result<Command, PortError> {
        self.check_command_then(key, dir, cwd, shell, None, check)
    }

    /// The command of a whole check under `key`: `check`, or for a split
    /// check `check_build` then `check_test`, each with `{archive}` in the
    /// run's temp dir and `{source}` the checkout `cwd` (`split.rs`).
    pub(super) fn whole_check_command(
        &self,
        key: &str,
        dir: &Path,
        cwd: &Path,
        total: Option<Duration>,
        check: &CheckOrder,
    ) -> Result<Command, PortError> {
        let Some(split) = &check.split else {
            let shell = ["-c".to_string(), check.check.clone()];
            return self.check_command_for(key, dir, cwd, &shell, check);
        };
        // A base run of either half runs the whole check at the base, in
        // its own temp dir: the kept archive is the branch's.
        if let Some(phase) = check.phase
            && !key.ends_with(BASE_SUFFIX)
        {
            return self.phase_command(key, dir, cwd, split, phase, check);
        }
        let split = split.filled(&temp_dir(&self.config.check_tmp, key), cwd);
        let shell = ["-c".to_string(), split.build];
        self.check_command_then(key, dir, cwd, &shell, Some((&split.test, total)), check)
    }

    /// A check's command, with `then` run after it passes, under a timeout
    /// of its own.
    fn check_command_then(
        &self,
        key: &str,
        dir: &Path,
        cwd: &Path,
        shell: &[String],
        then: Option<(&str, Option<Duration>)>,
        check: &CheckOrder,
    ) -> Result<Command, PortError> {
        let tmp = temp_dir(&self.config.check_tmp, key);
        let mut command = self.supervisor(dir);
        command
            .arg("--cwd")
            .arg(cwd)
            .arg("--tmp")
            .arg(&tmp)
            .arg("--timeout-ms")
            .arg(check.check_timeout_ms.to_string())
            .arg("--merge-stderr");
        if let Some((then, total)) = then {
            command.arg("--then").arg(then);
            // Both halves together stay inside what is left of the limit.
            if let Some(total) = total {
                command
                    .arg("--total-timeout-ms")
                    .arg(total.as_millis().to_string());
            }
        }
        if let Some(report) = &check.test_report {
            command.arg("--test-report").arg(report);
        }
        command.env_clear();
        let names = CHECK_ENV
            .into_iter()
            .chain(check.check_env.iter().map(String::as_str));
        for (name, value) in check_env_values(names, &self.config.path) {
            command.env(name, value);
        }
        let cores = std::thread::available_parallelism().map_or(1, |cores| cores.get());
        for (name, value) in build_share(check, cores) {
            command.env(name, value);
        }
        command.env("TMPDIR", &tmp);
        // The checkout the check runs in (a slot's, not the lane's), for
        // the form check of a `yard job end` it runs. Canonical, so it is
        // the path `pwd` prints there even with a link above it (`/tmp` on
        // macOS).
        let worktree = fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
        command.env("YARD_WORKTREE", worktree);
        // The tests the ticket's last failed check named, for the repo's
        // command to run first (ci-throughput.md section 5).
        if !check.failed_first.is_empty() {
            command.env("YARD_FAILED_FIRST", check.failed_first.join("\n"));
        }
        self.git_env(&mut command)?;
        command.args(["--", "/bin/sh"]);
        // A cargo that finds no sccache server starts one inside this run's
        // group, which a stop kills, and with this run's `TMPDIR`, which is
        // removed when it ends: so the shared server is started first,
        // outside the run (`sccache.rs`).
        self.start_sccache(cwd, &self.check_job_env(&check.check_env))?;
        command.args(shell);
        Ok(command)
    }

    /// Give a job what every git process yard starts gets: yard's own git
    /// config in place of the host's, and on another host the network API
    /// and the lane's token in place of a config path.
    pub(super) fn git_env(&self, command: &mut Command) -> Result<(), PortError> {
        for (name, value) in self.git.env()? {
            match value {
                Some(value) => command.env(name, value),
                None => command.env_remove(name),
            };
        }
        Ok(())
    }

    /// Start the supervisor and return its pid once it holds the job's lock,
    /// or another supervisor does.
    pub(super) fn spawn_supervisor(
        &self,
        dir: &Path,
        mut command: Command,
    ) -> Result<u32, PortError> {
        let log_path = dir.join("supervise.log");
        let log = fs::File::create(&log_path).map_err(io_failed(&log_path))?;
        // The supervisor's inventory travels only through stdin, never its
        // argv, recorded order or a temporary file. The child gets null stdin.
        let inventory = serde_json::to_vec(&self.output_secrets())
            .map_err(|_| failed("could not prepare output secret inventory".to_string()))?;
        let mut child = command
            .stdin(Stdio::piped())
            .stderr(log)
            .spawn()
            .map_err(|error| failed(format!("starting yard supervise: {error}")))?;
        if let Some(mut stdin) = child.stdin.take() {
            use std::io::Write;
            stdin
                .write_all(&inventory)
                .map_err(|_| failed("could not send output secret inventory".to_string()))?;
        }
        let lock = dir.join("lock");
        let deadline = Instant::now() + LOCK_WAIT;
        let outcome = loop {
            if lock.exists() {
                break Ok(());
            }
            let status = child.try_wait();
            match status.map_err(|e| failed(format!("waiting on yard supervise: {e}")))? {
                Some(status) if lock.exists() || status.code() == Some(LOCKED) => break Ok(()),
                Some(status) => {
                    let log = fs::read_to_string(&log_path).unwrap_or_default();
                    let log = log.trim();
                    break Err(failed(format!("yard supervise: {status}: {log}")));
                }
                None if Instant::now() >= deadline => {
                    break Err(failed("yard supervise did not lock its job".to_string()));
                }
                None => thread::sleep(POLL / 4),
            }
        };
        // Reap it when it ends, so it never lingers as a zombie of ours.
        let pid = child.id();
        thread::spawn(move || child.wait());
        outcome.map(|()| pid)
    }

    /// How the supervisor recorded the job ended, waiting at most `timeout`:
    /// `None` while it still runs. A supervisor gone with no `exit` written
    /// is recorded as `lost`. A job is not taken as ended while its token
    /// file or its activation's temp dir is left, whether the supervisor
    /// wrote `exit` or died without it: the removal is tried again every
    /// [`POLL`] until it works or `timeout` is spent, and the job reads as
    /// still running meanwhile, not as a failure.
    pub(super) fn supervised(
        &self,
        key: &str,
        timeout: Duration,
    ) -> Result<Option<String>, PortError> {
        let dir = self.dir(key);
        let exit = dir.join("exit");
        let until = Instant::now() + timeout;
        // `exit` is read at every poll; whether the supervisor lives, which
        // starts `ps`, at most once a [`LIVENESS`].
        let begun = Instant::now();
        let mut ask_alive = AskAlive::default();
        // Once the supervisor is found dead it stays dead: the probe is not
        // throttled again, so a removal is retried every poll.
        let mut dead = false;
        // Set once `end_job` has stopped the session and stopped only at a
        // file or dir it could not remove: a retry then tries the removal and
        // nothing else, so no `ps` is started at each poll.
        let mut session_stopped = false;
        loop {
            let kept = if let Some(ended) = read(&exit)? {
                match self.remove_left(key) {
                    Ok(()) => return Ok(Some(ended)),
                    Err(error) => error,
                }
            } else {
                let lock = dir.join("lock");
                let lock = read(&lock)?.ok_or_else(|| failed(format!("no job under key {key}")))?;
                if lock.trim() == STOPPED {
                    // A stop took the lock and its `exit` may not be written yet.
                    self.end(key, &lock, "stopped", "the job was stopped")?;
                    return Ok(Some("stopped".to_string()));
                }
                if !dead && (!ask_alive.due(begun.elapsed()) || alive(&lock)) {
                    let now = Instant::now();
                    if now >= until {
                        return Ok(None);
                    }
                    thread::sleep(POLL.min(until - now));
                    continue;
                }
                dead = true;
                // It may have written `exit` just before it ended.
                if let Some(ended) = read(&exit)? {
                    match self.remove_left(key) {
                        Ok(()) => return Ok(Some(ended)),
                        Err(error) => error,
                    }
                } else {
                    match self.end_job(key, &lock, "lost", LOST_NOTE, session_stopped) {
                        Ok(()) => return Ok(Some("lost".to_string())),
                        Err(EndError::Kept(error)) => {
                            session_stopped = true;
                            error
                        }
                        Err(EndError::Other(error)) => return Err(error),
                    }
                }
            };
            let now = Instant::now();
            if now >= until {
                eprintln!("yard: {key} has not ended: {kept}; trying again");
                return Ok(None);
            }
            thread::sleep(POLL.min(until - now));
        }
    }

    /// Remove what a job that has ended may have left: its token file, an
    /// activation's temp dir, when its supervisor could not remove it or died
    /// first, and a check's old-named one ([`old_temp_dir`]), as its
    /// supervisor removed only the dir it was given. Only that last one is
    /// just logged when it cannot be removed.
    fn remove_left(&self, key: &str) -> Result<(), PortError> {
        let dir = self.dir(key);
        builtin::remove_token(&dir).map_err(io_failed(&dir.join(builtin::TOKEN_FILE)))?;
        // It leads to a dir with no token now: a failure is only logged.
        if let Err(error) = fiber_env::release(&dir) {
            eprintln!("yard: {key}: could not remove the Fiber session's path: {error}");
        }
        let check_tmp = &self.config.check_tmp;
        match self.kind(key)? {
            JobKind::Check => {
                let left = old_temp_dir(check_tmp, key);
                if let Err(error) = supervise::remove_tree(&left) {
                    eprintln!("yard: {key}: could not remove {}: {error}", left.display());
                }
                Ok(())
            }
            JobKind::Activation => {
                let tmp = activation_temp_dir(check_tmp, key);
                activation_tmp::remove(&dir, &tmp).map_err(io_failed(&tmp))
            }
            _ if ordered_harness(&dir).is_some_and(|picked| picked.name == "fiber") => {
                let tmp = fiber_temp_dir(check_tmp, key);
                activation_tmp::remove(&dir, &tmp).map_err(io_failed(&tmp))
            }
            _ => Ok(()),
        }
    }

    /// Stop the supervisor's session and what it started: kill the session
    /// and see it empty, then remove a check's or an activation's temp dir.
    /// Then, unless the supervisor wrote `exit`, record `ended` with `note`.
    /// Any step that fails is an error and nothing is recorded.
    ///
    /// A `lock` a stop took (see [`supervise`]) names no supervisor and
    /// nothing was started: only `exit` is written, as `stopped`.
    pub(super) fn end(
        &self,
        key: &str,
        lock: &str,
        ended: &str,
        note: &str,
    ) -> Result<(), PortError> {
        self.end_job(key, lock, ended, note, false)
            .map_err(PortError::from)
    }

    /// [`Self::end`], saying whether it stopped at a token file or an
    /// activation's temp dir it could not remove: the job is then still to
    /// end, and the removal is tried again.
    ///
    /// `session_stopped` says an earlier call stopped the session and left
    /// only that: the session is not stopped again.
    pub(super) fn end_job(
        &self,
        key: &str,
        lock: &str,
        ended: &str,
        note: &str,
        session_stopped: bool,
    ) -> Result<(), EndError> {
        let dir = self.dir(key);
        let exit = dir.join("exit");
        if lock.trim() == STOPPED {
            if read(&exit)?.is_some() {
                return Ok(());
            }
            return Ok(write_exit(&dir, &exit, STOPPED)?);
        }
        let kind = match self.kind(key) {
            Ok(kind) => kind,
            // The dir went while it was stopped: a supervisor the lock names
            // is still stopped, and nothing is left to record the end in.
            Err(_) if !dir.is_dir() => {
                if !session_stopped && !lock.trim().is_empty() {
                    stop_session(lock)?;
                }
                return Ok(());
            }
            Err(error) => return Err(error.into()),
        };
        let model = kind != JobKind::Check;
        if model && !session_stopped && read(&exit)?.is_none() && builtin::stop(&dir) {
            // Asked to stop, the supervisor stops its harness and records
            // the end; its session is killed after, if it has not.
            let until = Instant::now() + CTL_STOP_WAIT;
            while read(&exit)?.is_none() && Instant::now() < until {
                thread::sleep(POLL / 4);
            }
        }
        // An empty lock names no supervisor: there is no session to stop.
        if !session_stopped && read(&exit)?.is_none() && !lock.trim().is_empty() {
            stop_session(lock)?;
        }
        // A check's process that left the session carries its mark (t-755).
        if !model && !session_stopped {
            if let Some(cgroup) = CheckCgroup::find(dir.as_os_str()) {
                let left = cgroup.kill(STOP_WAIT);
                if !left.is_empty() {
                    eprintln!("yard: {key}: still running in the check's cgroup: {left:?}");
                }
                if let Some(kept) = cgroup.kept_note() {
                    let _ = supervise::append(&dir.join("stdout"), &format!("\nyard: {kept}\n"));
                }
            }
            match kill_marked(dir.as_os_str(), STOP_WAIT, None) {
                Ok(left) => {
                    if let Some(note) = left.note() {
                        eprintln!("yard: {key}: {note}");
                    }
                }
                Err(error) => {
                    eprintln!("yard: {key}: could not look for what the check started: {error}")
                }
            }
        }
        // So does a model job's, unless Fiber ran it (t-1757). Its supervisor
        // ends these itself; this is for one that died first.
        if model
            && !session_stopped
            && let Some(note) = end_started(&dir, false, None, None)
        {
            let _ = supervise::append(&dir.join("stderr"), &format!("\nyard: {note}\n"));
        }
        // A dead Fiber supervisor may have left the hub generating without
        // any process to sweep. Close its recorded session before recording
        // the job lost, and retry recovery if the hub cannot confirm it.
        if ended == "lost"
            && model
            && !session_stopped
            && read(&exit)?.is_none()
            && ordered_harness(&dir).is_some_and(|h| h.name == "fiber")
            && let Some(session) = builtin::session(&dir)
        {
            let order =
                read(&dir.join(ORDER))?.ok_or_else(|| failed(format!("no order for job {key}")))?;
            let order: Order = serde_json::from_str(&order)
                .map_err(|e| failed(format!("job {key}: order: {e}")))?;
            if !harness::fiber::stop::stop(&order.env, &session, CTL_STOP_WAIT).stopped {
                return Err(failed(format!("job {key}: Fiber session could not be closed")).into());
            }
        }
        // A Fiber session's commands go by its mark, which a job that resumed
        // the session shares: a job that recorded its end already ended its
        // own, and a late stop of it must not end the later job's.
        if model
            && !session_stopped
            && read(&exit)?.is_none()
            && let Some(note) = end_fiber(&dir)
        {
            let _ = supervise::append(&dir.join("stderr"), &format!("\nyard: {note}\n"));
        }
        // A token file or temp dir a model job left, killed before it
        // removed it, goes with it.
        if model {
            self.remove_left(key).map_err(EndError::Kept)?;
        } else {
            let check_tmp = &self.config.check_tmp;
            for tmp in [temp_dir(check_tmp, key), old_temp_dir(check_tmp, key)] {
                supervise::remove_tree(&tmp).map_err(io_failed(&tmp))?;
            }
        }
        // The supervisor may have written `exit` just before it was stopped.
        if read(&exit)?.is_some() {
            return Ok(());
        }
        let _ = supervise::append(&dir.join("stdout"), &format!("\nyard: {note}\n"));
        Ok(write_exit(&dir, &exit, ended)?)
    }

    /// The harness the job under `key` was ordered on, where its order is on
    /// record.
    pub(crate) fn harness_name(&self, key: &str) -> Option<String> {
        ordered_harness(&self.dir(key)).map(|picked| picked.name)
    }

    /// The harness that serves `model` now.
    pub(crate) fn serving_harness(&self, model: &str) -> Option<String> {
        let now = self.config.harness.serving(model)?;
        Some(now.name.clone())
    }

    /// Whether `order` can resume the job `from`: by this runner's record of
    /// it, or by the session the order names when it has none.
    pub(super) fn resumable(&self, from: &str, order: &Order) -> Result<(), PortError> {
        check_key(from)?;
        if order.resume_session.is_some() && !self.dir(from).join("order.json").exists() {
            // The temp dir such a session keeps is the earlier account's.
            if harness_of(order).is_ok_and(|picked| !picked.carries_env) {
                return Err(failed(format!(
                    "job {from} ran in another account, whose temp dir its session keeps"
                )));
            }
            return Ok(());
        }
        self.resumable_id(from).map(drop)
    }

    /// The harness session id a job resuming the ended model job `key`
    /// continues, when its stream showed one.
    pub(super) fn resumable_id(&self, key: &str) -> Result<String, PortError> {
        check_key(key)?;
        let dir = self.dir(key);
        let kind = self.kind(key)?;
        // The session keeps the `TMPDIR` it was started with. One from before
        // that path was recorded cannot be led to a new activation's dir, so
        // the activation starts fresh.
        if kind == JobKind::Activation
            && ordered_harness(&dir).is_some_and(|picked| !picked.carries_env)
            && activation_tmp::session_path(&dir)
                .map_err(io_failed(&dir))?
                .is_none()
        {
            return Err(failed(format!(
                "job {key} did not record its session's temp dir"
            )));
        }
        // A session that could not reach yardd would not reach it resumed.
        if crate::ports::job_runner::reach::lost(&dir) {
            return Err(failed(format!("job {key}'s session could not reach yardd")));
        }
        let id = match kind {
            JobKind::Check => None,
            _ => builtin::session(&dir),
        };
        id.ok_or_else(|| failed(format!("job {key} has no harness session to resume")))
    }

    /// The model job's record once it has ended, waiting at most `timeout`:
    /// `None` while it runs, `Err(state)` when it is decided without one.
    /// The record is the one its supervisor kept.
    pub(super) fn ended_record(
        &self,
        key: &str,
        timeout: Duration,
    ) -> Result<Option<Result<Option<Value>, JobState>>, PortError> {
        let Some(ended) = self.supervised(key, timeout)? else {
            return Ok(None);
        };
        if ended.trim() != "0" {
            return Ok(Some(Err(JobState::Failed)));
        }
        Ok(Some(Ok(builtin::read_record(&self.dir(key)))))
    }

    /// The lane worktree a check ran in, as its inputs recorded it.
    pub(super) fn lane(&self, key: &str) -> Result<PathBuf, PortError> {
        let path = self.dir(key).join("worktree");
        let lane =
            read(&path)?.ok_or_else(|| failed(format!("{}: no worktree", path.display())))?;
        Ok(PathBuf::from(lane))
    }

    /// The tests a check's log names as failed. Empty when it has no log.
    pub(crate) fn check_failed(&self, key: &str) -> Result<Vec<String>, PortError> {
        Ok(self.check_named(key)?.0)
    }

    /// The tests a check's log names as failed (its test report, when the
    /// repo sets `test_report`), and, when it was killed at its timeout, the
    /// tests its log names as still running then. Each empty when it has no
    /// log or report.
    pub(super) fn check_named(&self, key: &str) -> Result<(Vec<String>, Vec<String>), PortError> {
        let log = read(&self.dir(key).join("stdout"))?.unwrap_or_default();
        let named = match (self.report(key), &self.config.failed_test_pattern) {
            (Some(report), _) => report.failed(),
            (None, Some(patterns)) => patterns.compile().map_err(failed)?.failed_tests(&log),
            (None, None) => failed_tests(&log),
        };
        if !self.timed_out_check(key)? {
            return Ok((named, Vec::new()));
        }
        let pattern = self
            .config
            .running_test_pattern
            .as_deref()
            .unwrap_or(RUNNING_TEST_PATTERN);
        let running = FailedTestPattern::for_key("running_test_pattern", pattern)
            .map_err(failed)?
            .failed_tests(&log)
            .into_iter()
            // A test that warned and then finished before the kill (libtest's
            // `test <name> ... ok`) is not the hang.
            .filter(|test| {
                !named.contains(test)
                    && !log
                        .lines()
                        .any(|line| line.contains(&format!("test {test} ... ")))
            })
            .collect();
        Ok((named, running))
    }

    /// The scans the failed check under `key` names, in the log its failure
    /// is read from. None when its rerun passed.
    pub(super) fn check_scans(&self, key: &str) -> Result<Vec<String>, PortError> {
        for run in [key.to_string(), rerun_key(key)] {
            let exit = read(&self.dir(&run).join("exit"))?;
            if exit.is_some_and(|exit| exit.trim() == "0") {
                return Ok(Vec::new());
            }
        }
        let log = read(&self.after_rerun(key)?.log)?.unwrap_or_default();
        Ok(failed_scans(&log))
    }

    /// The test report the run under `key` left, when the repo sets one.
    pub(super) fn report(&self, key: &str) -> Option<Report> {
        let _ = self.config.test_report.as_ref()?;
        Some(Report::of_dir(&self.dir(key)))
    }

    /// What was wrong with the check's report, else its rerun's: `None` when
    /// each that ran was read, or the repo sets none.
    pub(super) fn report_problem(&self, key: &str) -> Result<Option<String>, PortError> {
        let rerun = rerun_key(key);
        let reran = read(&self.dir(&rerun).join("exit"))?.is_some();
        let problem = |key: &str| self.report(key).and_then(|report| report.problem());
        Ok(problem(key).or_else(|| reran.then(|| problem(&rerun)).flatten()))
    }

    /// Whether the check (or base run) under `key` was killed at its timeout.
    pub(super) fn timed_out_check(&self, key: &str) -> Result<bool, PortError> {
        let exit = read(&self.dir(key).join("exit"))?.unwrap_or_default();
        Ok(CheckEnd::of(&exit) == CheckEnd::TimedOut)
    }

    /// What a failed check leaves for the rest of the failed-check path
    /// after its rerun: the tests that failed again, those that passed
    /// on the rerun (flaky), and the log that says the first failed. A check
    /// with no rerun keeps every test its log names. A test is flaky only when its rerun names it as passing
    /// ([`LiveJobRunner::passed_in`]); a count of passes never stands in for
    /// names, and a name the rerun does not report stays failed, whatever
    /// the rerun's exit, whole check or not. Only when the first run named
    /// no test does a rerun that exited 0 name none (the conductor records
    /// that as the check's own flake). A
    /// rerun that ended some way other than passing or failing (lost, timed
    /// out, stopped) leaves them all failed. A test only the rerun names
    /// failed is not added to the first run's unresolved ones: the log is
    /// then the first run's, which does not say it failed (t-1386). When no
    /// first-run test is left yet the rerun failed, what the rerun itself
    /// names failed goes on, and the log is the rerun's.
    pub(super) fn after_rerun(&self, key: &str) -> Result<AfterRerun, PortError> {
        let first = self.check_failed(key)?;
        let rerun = rerun_key(key);
        let own_log = |failed, flaky| AfterRerun {
            failed,
            flaky,
            log: self.dir(key).join("stdout"),
        };
        let Some(again) = read(&self.dir(&rerun).join("exit"))? else {
            return Ok(own_log(first, Vec::new()));
        };
        let passed = again.trim() == "0";
        // The first run named no test, so there is no name to check: a clean
        // whole-check rerun is the check's own flake.
        if passed && first.is_empty() {
            return Ok(own_log(Vec::new(), Vec::new()));
        }
        if !passed && CheckEnd::of(&again) != CheckEnd::Failed {
            return Ok(own_log(first, Vec::new()));
        }
        let (flaky, mut still) = self.passed_in(&rerun, passed, first)?;
        // A test whose first attempt could not build its program has not
        // demonstrated a flaky test. Keep that failure for repair instead.
        let remote_first = self
            .recorded_order(key)?
            .and_then(|order| order.check)
            .is_some_and(|check| check.first.is_some());
        let build_failed = match (remote_first, self.report(key)) {
            // A build error confined to the machine cannot fail this ticket.
            (true, _) => Vec::new(),
            (false, Some(report)) => report.build_failed(),
            (false, None) => {
                let log = read(&self.dir(key).join("stdout"))?.unwrap_or_default();
                if crate::ports::job_runner::test_report::build_failed_output(&log) {
                    self.check_failed(key)?
                } else {
                    Vec::new()
                }
            }
        };
        let mut actual_flaky = Vec::new();
        for test in flaky {
            if build_failed.contains(&test) {
                still.push(test);
            } else {
                actual_flaky.push(test);
            }
        }
        let flaky = actual_flaky;
        if passed || !still.is_empty() {
            return Ok(own_log(still, flaky));
        }
        let failed = self.check_failed(&rerun)?;
        // Neither run named a test: the check's own log stands.
        if failed.is_empty() && flaky.is_empty() {
            return Ok(own_log(failed, flaky));
        }
        Ok(AfterRerun {
            failed,
            flaky,
            log: self.dir(&rerun).join("stdout"),
        })
    }

    /// Split `tests`, the failed tests of a check, by what its rerun under
    /// `rerun` shows: `(passed, still failed)`. A test passed only when the
    /// rerun names it so, and not as failed:
    /// - with `test_report`, the rerun's report lists it passed, a name with
    ///   a space as any other (a missing or unreadable report passes none);
    /// - else a console test (a name with a space): the whole console suite
    ///   reruns, so it passed when the rerun exited 0 (`exited_ok`) and its
    ///   log names no failure of it;
    /// - else the rerun's log has a line the repo's `passed_test_pattern`
    ///   reads it from (default: libtest's `test <name> ... ok`).
    pub(super) fn passed_in(
        &self,
        rerun: &str,
        exited_ok: bool,
        tests: Vec<String>,
    ) -> Result<(Vec<String>, Vec<String>), PortError> {
        let failed_again = self.check_failed(rerun)?;
        let report = self.report(rerun);
        let log = read(&self.dir(rerun).join("stdout"))?.unwrap_or_default();
        let named = match &self.config.passed_test_pattern {
            Some(patterns) => patterns
                .compile_for("passed_test_pattern")
                .map_err(failed)?
                .failed_tests(&log),
            None => libtest_passed(&log),
        };
        Ok(tests.into_iter().partition(|test| {
            !failed_again.contains(test)
                && if let Some(report) = &report {
                    report.passes(test)
                } else if test.contains(' ') {
                    exited_ok
                } else {
                    named.contains(test)
                }
        }))
    }

    /// The tests a failed check's rerun runs by name, or `None` when it runs
    /// the whole check: when the check's recorded order has no `check_tests`,
    /// its log names no failed test, or a scan failed alongside the tests.
    /// A test-only rerun cannot establish whether that scan still fails.
    pub(super) fn rerun_names(&self, key: &str) -> Result<Option<Vec<String>>, PortError> {
        let names = self.check_failed(key)?;
        let log = read(&self.dir(key).join("stdout"))?.unwrap_or_default();
        let tests = self.recorded_check_order(key)?.check_tests;
        Ok(
            (tests.is_some() && !names.is_empty() && failed_scans(&log).is_empty())
                .then_some(names),
        )
    }

    /// The check settings the order of `key` recorded; this runner's own when
    /// it recorded none.
    pub(super) fn recorded_check_order(&self, key: &str) -> Result<CheckOrder, PortError> {
        let recorded = read(&self.dir(key).join(ORDER))?;
        let recorded = recorded.and_then(|text| serde_json::from_str::<Order>(&text).ok());
        Ok(recorded
            .and_then(|order| order.check)
            .unwrap_or_else(|| self.check_order()))
    }

    /// Start a failed check's rerun, once, in the checkout the check ran in
    /// (its slot's, or its lane's worktree) on the head it checked: its failed tests with the check's `check_tests`, or the
    /// whole check ([`LiveJobRunner::rerun_names`]). It runs under the
    /// check's own limit: what is left of `check_timeout` after the check's
    /// run. With nothing left it is stopped before it starts, and the
    /// failure stands.
    pub(super) fn start_rerun(&self, key: &str, rerun: &str) -> Result<(), PortError> {
        // Registered before the lock is read: a stop that takes the lock
        // after this read finds the start and waits for it, so the slot is
        // not freed while the start resets and cleans its checkout; one that
        // took it before is seen by the read, and nothing is touched.
        let _start = RerunStart::register(self.dir(rerun));
        self.write_base_inputs(rerun)?;
        let dir = self.dir(rerun);
        if dir.join("lock").exists() {
            return Ok(());
        }
        // `wait_check` starts no rerun for a check whose token this runner
        // lost in a restart, as one with none would fail to authenticate;
        // refuse one here all the same.
        if self.lost_token(key) {
            return Err(failed(format!(
                "check {key} has no lane token since the runner restarted: its rerun waits for one"
            )));
        }
        // The check's settings are the ones its order recorded, as for the
        // run it reruns.
        let recorded = self.recorded_order(key)?;
        let mut order = self.recorded_check_order(key)?;
        let names = self.rerun_names(key)?.unwrap_or_default();
        // A split check's test job reruns `check_test` alone, on the archive
        // its build left (ci-throughput.md section 5).
        let testing = matches!(order.phase, Some(super::super::CheckPhase::Test { .. }));
        let shell = match (&order.check_tests, names.is_empty()) {
            (Some(tests), false) if !testing => {
                let mut shell = vec![
                    "-c".to_string(),
                    format!("{tests} \"$@\""),
                    "sh".to_string(),
                ];
                shell.extend(names.iter().cloned());
                Some(shell)
            }
            _ => None,
        };
        // A whole split check reruns both phases, each with a timeout of its
        // own: its limit is two timeouts, and neither phase gets more than
        // one.
        let phases = match (&shell, &order.split) {
            (None, Some(_)) if order.phase.is_none() => 2,
            _ => 1,
        };
        let limit = Duration::from_millis(order.check_timeout_ms);
        let left = (limit * phases).saturating_sub(self.ran_for(key));
        if left < Duration::from_secs(1) {
            return self.stop_run(rerun);
        }
        order.check_timeout_ms = u64::try_from(left.min(limit).as_millis()).unwrap_or(u64::MAX);
        let total = (phases == 2).then_some(left);
        // The rerun runs where the check ran: in its slot's checkout, made
        // ready again for the commit it checked, with `check_env` filled for
        // that slot (repos.md section 3). A check with no slot runs in its
        // lane's worktree.
        let (cwd, order, slot) = match &recorded {
            Some(recorded) => {
                let rev = recorded.head.as_ref().map(|head| head.0.as_str());
                self.ready_slot(key, recorded, &order, rev)?
            }
            None => {
                let order = CheckOrder {
                    check_env: slots::fill_check_env(&order.check_env, None),
                    ..order
                };
                (self.lane(key)?, order, None)
            }
        };
        let mut command = match &shell {
            Some(shell) => self.check_command_for(rerun, &dir, &cwd, shell, &order)?,
            None => self.whole_check_command(rerun, &dir, &cwd, total, &order)?,
        };
        // The rerun uses its check's tools.
        self.tools_env(&mut command, &self.dir(key), &[]);
        let command = self.with_lane_token(command, self.lane_token(key).as_ref())?;
        self.spawn_in_slot(&dir, command, slot)
    }

    /// How long the job under `key` ran: from its supervisor taking the lock
    /// to its `exit`. Zero when either time cannot be read.
    pub(super) fn ran_for(&self, key: &str) -> Duration {
        let dir = self.dir(key);
        let modified = |name: &str| fs::metadata(dir.join(name)).and_then(|meta| meta.modified());
        match (modified("lock"), modified("exit")) {
            (Ok(start), Ok(end)) => end.duration_since(start).unwrap_or_default(),
            _ => Duration::ZERO,
        }
    }

    /// The inputs of a check's base run or rerun, written once.
    pub(super) fn write_base_inputs(&self, base: &str) -> Result<(), PortError> {
        if self.dir(base).join("kind").is_file() {
            return Ok(());
        }
        self.write_dir(base, |temp| {
            let kind = temp.join("kind");
            fs::write(&kind, JobKind::Check.to_string()).map_err(io_failed(&kind))?;
            let findings = temp.join("findings");
            fs::write(&findings, "[]").map_err(io_failed(&findings))
        })
    }

    /// Start the base run of a failed check within `timeout`: `true` once it
    /// is started, or stopped. The start runs on its own thread, since git may
    /// wait on the clone lock; a start still running at the timeout is
    /// awaited by the next call.
    pub(super) fn start_base_within(
        &self,
        key: &str,
        base: &str,
        names: &[String],
        timeout: Duration,
    ) -> Result<bool, PortError> {
        if self.dir(base).join("lock").exists() {
            return Ok(true);
        }
        let dir = self.dir(base);
        let setup = SETUPS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(dir.clone())
            .or_insert_with(|| self.spawn_base(key, base, names))
            .clone();
        let state = setup.state.lock().unwrap_or_else(PoisonError::into_inner);
        let (mut state, _) = setup
            .done
            .wait_timeout_while(state, timeout, |state| !state.finished)
            .unwrap_or_else(PoisonError::into_inner);
        if !state.finished {
            return Ok(false);
        }
        let result = state.result.take();
        drop(state);
        SETUPS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&dir);
        match result {
            Some(started) => started.map(|()| true),
            // Another call took the result: the start is over, and was
            // either made or refused there.
            None => Ok(true),
        }
    }

    pub(super) fn spawn_base(&self, key: &str, base: &str, names: &[String]) -> Arc<Setup> {
        let setup = Arc::new(Setup::default());
        #[allow(unused_mut)]
        let mut runner = LiveJobRunner::new((*self.config).clone())
            .with_test_threads(self.test_threads)
            .with_tokens(self.tokens.clone())
            .with_base_runs(self.base_runs.clone());
        #[cfg(test)]
        {
            runner.sample_every = self.sample_every;
        }
        let (key, base, names) = (key.to_string(), base.to_string(), names.to_vec());
        let finishing = Finishing(setup.clone());
        thread::spawn(move || {
            let result = runner.start_base(&key, &base, &names);
            finishing.0.finish(result);
        });
        setup
    }

    /// Start the base run of a failed check: `names` run again with the repo's
    /// `check_tests` on a worktree at the base branch's tip, under the check's
    /// own supervisor and timeout. Idempotent: a checkout or a run already
    /// there is kept. A stop that claimed the run first leaves neither a run
    /// nor a checkout.
    pub(super) fn start_base(
        &self,
        key: &str,
        base: &str,
        names: &[String],
    ) -> Result<(), PortError> {
        let Some(tests) = &self.config.check_tests else {
            return Err(failed(
                "a check with no check_tests has no base run".to_string(),
            ));
        };
        // The check ran with a token this runner no longer holds (it
        // restarted while the check ran, and tokens are never on disk): a
        // rerun with none would fail to authenticate and blame the lane for
        // a failure the base also has. `wait_check` makes no start for such
        // a check; refuse one here all the same.
        if self.lost_token(key) {
            return Err(failed(format!(
                "check {key} ran with a lane token this runner lost in a restart: its base run cannot run as the lane"
            )));
        }
        self.write_base_inputs(base)?;
        let dir = self.dir(base);
        // A stop that claimed the run first has locked it: the slot's
        // checkout is left as the check left it.
        if dir.join("lock").exists() {
            return Ok(());
        }
        // The same slot checks out the base branch, as last fetched, and
        // runs the failed tests there (repos.md section 3).
        let order = self
            .recorded_order(key)?
            .ok_or_else(|| failed(format!("check {key} recorded no order")))?;
        let check = order.check.clone().unwrap_or_else(|| self.check_order());
        let rev = format!("refs/remotes/origin/{}", self.config.base_branch);
        let (checkout, check, slot) = match order.slot {
            Some(_) => self.ready_slot(key, &order, &check, Some(&rev))?,
            // A check started with no slot, outside the gate, has its base
            // run in a checkout of its own, removed when it ends. Always
            // through the clone's lock, which tests for the checkout: one
            // that exists may be one another start is still writing.
            None => {
                let checkout = dir.join("checkout");
                self.git_for(key).add_base_worktree(
                    &self.lane(key)?,
                    &checkout,
                    &self.config.base_branch,
                )?;
                let check = CheckOrder {
                    check_env: slots::fill_check_env(&check.check_env, None),
                    ..check
                };
                (checkout, check, None)
            }
        };
        // Read after the checkout: a stop that claimed the run before this
        // read has locked it, and one that claims it later removes the
        // checkout, or, in a slot, waits for this start to end first.
        if read(&dir.join("lock"))?.is_some_and(|lock| lock.trim() == STOPPED) {
            return self.drop_base(key, base);
        }
        if !dir.join("lock").exists() {
            // The base run uses the branch's own copy of the rerun script
            // its command runs, so a change to the script governs the base
            // run too (D-864-11).
            overlay_check_files(tests, &self.lane(key)?, &checkout)?;
            let mut command = if check.split.is_some() && check.phase.is_some() {
                // A split check's tests read an archive the branch's build
                // made: the base run builds its own, then runs `check_test`,
                // each half under the base timeout (ci-throughput.md
                // section 5). It names no tests: `check_test` has no place
                // for them, as in its rerun.
                let mut order = check.clone();
                order.check_timeout_ms = order.base_timeout_ms.unwrap_or(order.check_timeout_ms);
                let total = Duration::from_millis(order.check_timeout_ms) * 2;
                self.whole_check_command(base, &dir, &checkout, Some(total), &order)?
            } else {
                let script = format!("{tests} \"$@\"");
                let mut shell = vec!["-c".to_string(), script, "sh".to_string()];
                shell.extend(names.iter().cloned());
                self.base_command(base, &dir, &checkout, &shell, &check)?
            };
            // The base run uses its check's tools.
            self.tools_env(&mut command, &self.dir(key), &[]);
            let command = self.with_lane_token(command, self.lane_token(key).as_ref())?;
            let mut started = self
                .base_runs
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            started.insert(dir.clone());
            drop(started);
            self.spawn_in_slot(&dir, command, slot)?;
        }
        Ok(())
    }

    /// Remove the base run of the check `key` that a restart of the runner
    /// interrupted, so it starts again (t-2330): one started before the
    /// restart that still runs, or whose supervisor died. One that ended on
    /// its own keeps its result.
    pub(super) fn drop_interrupted_base(&self, key: &str) -> Result<(), PortError> {
        let base = base_key(key);
        let dir = self.dir(&base);
        let Some(lock) = read(&dir.join("lock"))? else {
            return Ok(());
        };
        let ours = self
            .base_runs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(&dir);
        let exit = read(&dir.join("exit"))?;
        if ours || exit.is_some_and(|exit| exit.trim() != supervise::LOST) {
            return Ok(());
        }
        // A start nobody has collected would be taken for the new run's.
        self.await_base_start(&base);
        // Recorded as lost, so a restart before the dir goes finds it
        // interrupted still.
        self.end(&base, &lock, supervise::LOST, "the runner restarted")?;
        self.drop_base(key, &base)?;
        // Moved aside first, so no half-removed run is left under the key.
        let stale = self.dir(&format!("{base}-stale"));
        supervise::remove_tree(&stale).map_err(io_failed(&stale))?;
        fs::rename(&dir, &stale).map_err(io_failed(&dir))?;
        supervise::remove_tree(&stale).map_err(io_failed(&stale))
    }

    /// Remove a base run's worktree, once that run has ended. A check that
    /// never recorded its lane has no worktree to remove.
    pub(super) fn drop_base(&self, key: &str, base: &str) -> Result<(), PortError> {
        if !self.dir(base).join("checkout").exists() || !self.dir(key).join("worktree").exists() {
            return Ok(());
        }
        let lane = self.lane(key)?;
        self.git_for(key)
            .remove_base_worktree(&lane, &self.dir(base).join("checkout"))
    }

    /// Where the check `order` runs, at `rev`, and its settings with
    /// `check_env` filled (repos.md section 3). A check that holds a slot
    /// runs in that slot's checkout, made ready for `rev` (the commit to
    /// check, or the base branch for its base run), with `{slot}`,
    /// `{cache}` and `{slot_dir}` filled and the slot's directory made, or
    /// removed first when over `cache_max_gb`. Any failure is the start's:
    /// no check runs. One with no slot, or no commit, runs in the lane's
    /// worktree, and the entries that use a placeholder are left out.
    /// The paths returned keep the slot's directory from the sweeps: hand
    /// them to the supervisor with [`Self::spawn_in_slot`].
    pub(super) fn ready_slot(
        &self,
        key: &str,
        order: &Order,
        check: &CheckOrder,
        rev: Option<&str>,
    ) -> Result<(PathBuf, CheckOrder, Option<slots::SlotPaths>), PortError> {
        let mut check = check.clone();
        let (Some(slot), Some(rev)) = (order.slot, rev) else {
            check.check_env = slots::fill_check_env(&check.check_env, None);
            return Ok((order.worktree.clone(), check, None));
        };
        let worktrees = &self.config.worktrees;
        let repo = slots::repo_of(worktrees, &order.worktree).ok_or_else(|| {
            failed(format!(
                "{} is not a lane under {}",
                order.worktree.display(),
                worktrees.display()
            ))
        })?;
        let testing = matches!(check.phase, Some(super::super::CheckPhase::Test { .. }));
        let mut paths = match testing {
            true => slots::SlotPaths::test(worktrees, &repo, slot),
            false => slots::SlotPaths::new(worktrees, &repo, slot),
        };
        self.git_for(key)
            .ready_slot_checkout(&order.worktree, &paths.checkout, rev)?;
        if testing {
            fs::create_dir_all(&paths.slot_dir).map_err(io_failed(&paths.slot_dir))?;
        } else {
            paths
                .make(check.cache_max_gb)
                .map_err(io_failed(&paths.slot_dir))?;
        }
        check.check_env = slots::fill_check_env(&check.check_env, Some(&paths));
        Ok((paths.checkout.clone(), check, Some(paths)))
    }

    /// [`Self::spawn_supervisor`] for a job that builds in `slot`'s
    /// directory: the supervisor keeps the directory from then on.
    pub(super) fn spawn_in_slot(
        &self,
        dir: &Path,
        command: Command,
        slot: Option<slots::SlotPaths>,
    ) -> Result<(), PortError> {
        let pid = self.spawn_supervisor(dir, command)?;
        if let Some(paths) = slot {
            paths.hand_to(pid).map_err(io_failed(&paths.slot_dir))?;
        }
        Ok(())
    }

    /// The order recorded in the job dir `key`, if it can be read.
    pub(super) fn recorded_order(&self, key: &str) -> Result<Option<Order>, PortError> {
        let text = read(&self.dir(key).join(ORDER))?;
        Ok(text.and_then(|text| serde_json::from_str(&text).ok()))
    }

    /// The check settings this runner's config gives.
    pub(crate) fn check_order(&self) -> CheckOrder {
        let config = &self.config;
        CheckOrder {
            first: None,
            check: config.check.clone(),
            check_tests: config.check_tests.clone(),
            base_branch: config.base_branch.clone(),
            check_timeout_ms: u64::try_from(config.check_timeout.as_millis()).unwrap_or(u64::MAX),
            check_env: config.check_env.clone(),
            base_timeout_ms: Some(
                u64::try_from(config.base_timeout.as_millis()).unwrap_or(u64::MAX),
            ),
            failed_test_pattern: config.failed_test_pattern.clone(),
            passed_test_pattern: config.passed_test_pattern.clone(),
            cache_max_gb: config.cache_max_gb,
            running_test_pattern: config.running_test_pattern.clone(),
            test_report: config.test_report.clone(),
            builds: config.builds,
            build_threads: self.build_threads,
            split: config.check_split.clone(),
            phase: None,
            failed_first: Vec::new(),
            compare_base: false,
        }
    }
}

/// Write a job's `exit`. A job dir that is no longer there (removed on its
/// host while the job was stopped) has nothing to record the end in: that
/// is not an error, and the stop counts as done (t-888).
fn write_exit(dir: &Path, exit: &Path, ended: &str) -> Result<(), PortError> {
    match supervise::write_atomic(exit, ended) {
        Err(_) if !dir.is_dir() => Ok(()),
        written => written.map_err(io_failed(exit)),
    }
}

/// The rerun script a `check_tests` command runs: its first word when that is
/// a path (`scripts/rerun.sh`), or the first word after a shell and its
/// options (`bash scripts/rerun.sh`). A program (`cargo`) or a shell given its
/// command with `-c` names none, and a file only an argument names (`cargo
/// test --manifest-path Cargo.toml`) is not the script.
pub(super) fn rerun_script(tests: &str) -> Option<&str> {
    let mut words = tests.split_whitespace();
    let first = words.next()?;
    if first.contains('/') {
        return Some(first);
    }
    if !matches!(first, "sh" | "bash" | "zsh" | "dash") {
        return None;
    }
    let mut words = words.skip_while(|word| word.starts_with('-') && *word != "-c");
    words.next().filter(|word| !word.starts_with('-'))
}

/// Copy the rerun script of the `check_tests` command from the lane onto the
/// same path in the base `checkout`, so the base run runs the branch's copy of
/// it, not the base branch's older one. Nothing else the command names is
/// copied: a manifest or a config the branch changed would change which tests
/// the base run builds and runs. A script that is not a plain relative file in
/// the lane (an absolute path, a path with `..`) is left alone.
pub(super) fn overlay_check_files(
    tests: &str,
    lane: &Path,
    checkout: &Path,
) -> Result<(), PortError> {
    let Some(script) = rerun_script(tests) else {
        return Ok(());
    };
    let path = Path::new(script);
    let plain = path
        .components()
        .all(|part| matches!(part, std::path::Component::Normal(_)));
    let from = lane.join(path);
    let is_file = fs::symlink_metadata(&from).is_ok_and(|meta| meta.is_file());
    if !plain || !is_file {
        return Ok(());
    }
    // Walk the destination one part at a time, so the copy never goes
    // through a symlink the base checkout holds (a directory of the script's
    // path that points outside it): such a script is left alone. A symlink at
    // the script itself is replaced, not written through.
    let mut to = checkout.to_path_buf();
    let parts: Vec<_> = path.components().collect();
    for (at, part) in parts.iter().enumerate() {
        to.push(part);
        let last = at + 1 == parts.len();
        match fs::symlink_metadata(&to) {
            Ok(meta) if meta.is_symlink() && last => {
                fs::remove_file(&to).map_err(io_failed(&to))?;
            }
            Ok(meta) if meta.is_symlink() => return Ok(()),
            Ok(_) => {}
            Err(_) if !last => fs::create_dir(&to).map_err(io_failed(&to))?,
            Err(_) => {}
        }
    }
    fs::copy(&from, &to).map_err(io_failed(&to))?;
    Ok(())
}

#[cfg(test)]
mod write_exit_tests {
    use super::write_exit;
    use std::fs;

    #[test]
    fn an_exit_into_a_removed_job_dir_is_not_an_error_but_a_failed_write_into_a_dir_is() {
        let root = crate::testing::temp_path("t888-write-exit");
        let _ = fs::remove_dir_all(&root);
        crate::testing::remove_at_exit(&root);
        let gone = root.join("gone");
        write_exit(&gone, &gone.join("exit"), "stopped").unwrap();
        assert!(!gone.exists(), "a removed job dir is not made again");

        let dir = root.join("there");
        fs::create_dir_all(&dir).unwrap();
        write_exit(&dir, &dir.join("exit"), "stopped").unwrap();
        assert_eq!(fs::read_to_string(dir.join("exit")).unwrap(), "stopped");
        // `exit` a directory: the write fails while the job dir is there.
        let blocked = root.join("blocked");
        fs::create_dir_all(blocked.join("exit/x")).unwrap();
        assert!(write_exit(&blocked, &blocked.join("exit"), "stopped").is_err());
    }
}
