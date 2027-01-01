//! Preparing, launching, stopping and timing out a job.

use super::*;

impl LiveJobRunner {
    /// Resolve what policy decides about a job: for a model job its model,
    /// after the cross-family rule, and its filled brief; for a check the
    /// repo's check settings.
    pub(crate) fn prepare(&self, spec: &JobSpec) -> Result<Order, PortError> {
        self.prepare_refusing(spec, &self.config.harness.refuse)
    }

    /// [`LiveJobRunner::prepare`] for a host that refuses the harnesses
    /// `refused`: no entry on one of them is picked, and an activation
    /// whose model runs on one is refused.
    pub(crate) fn prepare_refusing(
        &self,
        spec: &JobSpec,
        refused: &[String],
    ) -> Result<Order, PortError> {
        let mut order = self.prepare_order(spec, refused)?;
        // Every model session yardd starts, on every harness, is told to
        // run its commands in the foreground (harness.md, section 1). It
        // rides beside the prompt, not in it: a resume replaces the prompt,
        // and the supervisor puts the section first, before the brief and `ending`.
        // A warm-up sends its one fixed message and nothing beside it.
        if order.prompt.is_some() && !order.warm_up {
            let every = self.config.briefs.read(EVERY_JOB_BRIEF).map_err(failed)?;
            // The CPU rule reaches every lane: a repo's `every-job.md`
            // replaces the first file, never this one (t-979).
            let shared = crate::briefs::Briefs::from(self.config.briefs.shared.clone());
            let cpu = shared.read(HOST_CPU_BRIEF).map_err(failed)?;
            let mut section = format!("{}\n\n{}", every.trim_end(), cpu.trim_end());
            if matches!(spec.kind, JobKind::Build | JobKind::Fix | JobKind::Diagnose) {
                let worktree = shared.read(JOB_WORKTREE_BRIEF).map_err(failed)?;
                section.push_str(&format!("\n\n{}", worktree.trim_end()));
            }
            order.every_job = Some(format!("{section}\n"));
        }
        if let Some(model) = &order.model {
            order.harness = self.config.harness.serving(model);
            harness_of(&order)?;
        }
        // The activation check uses this same launch, not a separate prompt.
        if spec.kind == JobKind::Activation
            && !order.warm_up
            && order.harness.as_ref().is_some_and(|h| h.name == "fiber")
            && let Some(section) = &mut order.every_job
        {
            section.push_str("\nFor every `yard` command, set `unconfined: true` on Fiber's shell tool so it can reach yardd. Listed everyday commands skip the reviewer; other commands still go to it. Run each `yard` command on its own, not joined to another command, and put flags after the subcommand. Write long text to a file and pass `--text-file`, not a heredoc. Keep the sandbox on for all other commands. Write every file the role makes in the folder it starts in, never in `/tmp`; on Fiber this replaces the general `$TMPDIR` line.\n");
        }
        refuse(&order, refused, "the job")?;
        Ok(order)
    }

    pub(crate) fn prepare_order(
        &self,
        spec: &JobSpec,
        refused: &[String],
    ) -> Result<Order, PortError> {
        let mut order = Order {
            outputs: None,
            kind: spec.kind,
            edit: spec.edit,
            ticket: (spec.ticket.0 > 0).then_some(spec.ticket),
            worktree: spec.worktree.clone(),
            findings: spec.findings.iter().map(|finding| finding.id.0).collect(),
            prompt: None,
            model: None,
            check: None,
            job_timeout_ms: None,
            resume: None,
            env: Vec::new(),
            thread_env: Vec::new(),
            start_within_secs: Some(START_WITHIN_SECS),
            token: spec.token.clone(),
            tools: None,
            pin_tools: false,
            review: None,
            harness: None,
            restore: None,
            compact_window_tokens: None,
            session_keep_days: None,
            slot: None,
            head: None,
            format: None,
            ending: None,
            every_job: None,
            system: None,
            role_tools: None,
            warm_up: false,
            auto_mode_settings: None,
            owner_messages: Vec::new(),
            token_limit: spec.token_limit,
            measure_build: false,
            resume_session: None,
            policy: None,
            check_log: None,
        };
        if spec.kind == JobKind::Check {
            let mut check = CheckOrder {
                builds: spec.builds,
                ..self.check_order()
            };
            // The merge step's check runs the repo's `merge_check` under the
            // check's timeout and environment; it names no test, so it has
            // no base run.
            if let Some(command) = &spec.command {
                check.check = command.run.clone();
                check.check_tests = None;
                check.split = None;
                if let Some(timeout) = command.timeout {
                    check.check_timeout_ms = u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX);
                }
            }
            // The gate runs a split check's tests as a second job, in a test
            // slot: this one builds alone (ci-throughput.md section 5).
            if spec.build_only && check.split.is_some() {
                check.phase = Some(super::super::CheckPhase::Build);
            }
            check.failed_first = spec.failed_first.clone();
            check.compare_base = spec.compare_base;
            order.check = Some(check);
            order.slot = spec.slot;
            order.head = spec.head.clone();
            return Ok(order);
        }
        // An activation's model is its role's, and its prompt the brief
        // `yardd` built: no list, no template.
        if spec.kind == JobKind::Activation {
            let job = spec
                .activation
                .as_ref()
                .ok_or_else(|| failed("an activation job names no activation".to_string()))?;
            order.model = Some(job.model.clone());
            // The fixed part leads the brief, between its two lines: it
            // rides apart, for the system prompt (roles.md section 6).
            let (system, prompt) = split_fixed(&spec.brief);
            order.system = system;
            order.prompt = Some(prompt);
            order.role_tools = job.role_tools.clone();
            order.auto_mode_settings = job.auto_mode_settings.clone();
            order.owner_messages = job.owner_messages.clone();
            order.job_timeout_ms = Some(job.timeout_ms);
            order.warm_up = job.warm_up;
            order.env = vec![(
                "CLAUDE_CODE_AUTO_COMPACT_WINDOW".to_string(),
                job.compact_window_tokens.to_string(),
            )];
            // A warm-up is no activation and reaches `yardd` as nobody.
            if !job.warm_up {
                order
                    .env
                    .insert(0, ("YARD_ACTIVATION".to_string(), job.id.to_string()));
                order.token = Some(LaneToken(job.token.clone()));
            } else {
                order.token = None;
            }
            // The role's output cap, for Claude Code's own limit on the output
            // one command reads back (roles.md section 1); none when unset.
            if let Some(chars) = job.command_output_max_chars {
                order
                    .env
                    .push(("BASH_MAX_OUTPUT_LENGTH".to_string(), chars.to_string()));
            }
            // The five-minute cache is set for this run only; `1h` is Claude Code's
            // own default and sets nothing (roles.md section 1).
            if job.prompt_cache.as_deref() == Some("5m") {
                order
                    .env
                    .push(("FORCE_PROMPT_CACHING_5M".to_string(), "1".to_string()));
            }
            return Ok(order);
        }
        // A repo's `check_env` that names `RUST_TEST_THREADS` keeps the
        // host's `test_threads` off the job (worker.md section 6c).
        order.thread_env = self
            .config
            .check_env
            .iter()
            .filter(|entry| names(entry, "RUST_TEST_THREADS"))
            .cloned()
            .collect();
        // A helper job's model and prompt are the activation's choice, and
        // it runs with the activation's id, marked delegated, and no token
        // (`docs/design/harness.md`, section 1): the `yard` it runs refuses
        // every write. A helper started with `--slot` keeps the token its
        // activation minted for it, which runs its own job's builds and
        // nothing else (t-1224); the marker in its environment tells the
        // launch, which reads the recorded order, to set its job key.
        if spec.kind == JobKind::Helper {
            let job = spec
                .activation
                .as_ref()
                .ok_or_else(|| failed("a helper job names no activation".to_string()))?;
            order.model = Some(job.model.clone());
            order.prompt = Some(spec.brief.clone());
            order.job_timeout_ms = Some(job.timeout_ms);
            order.outputs = job.outputs.clone();
            order.env = helper_env(job.id);
            if order.token.is_some() {
                order.env.push((SLOT_HELPER.to_string(), "1".to_string()));
            }
            return Ok(order);
        }
        order.model = Some(self.model(spec, refused)?);
        // A lane's model job ends by measuring the build output its worktree
        // holds, where the repo's builds belong in a slot (repos.md
        // section 6). A review job sent to the review worker runs in a
        // checkout of its own, which is not measured.
        order.measure_build = self.config.measure_build;
        // The author's jobs end by formatting their change; a merge repair
        // does not, so the resolution its review measures is its own.
        if matches!(spec.kind, JobKind::Build | JobKind::Fix) && spec.conflict.is_none() {
            order.format = self.config.format.clone();
        }
        order.job_timeout_ms = self
            .config
            .job_timeout
            .map(|limit| u64::try_from(limit.as_millis()).unwrap_or(u64::MAX));
        let name = match (&spec.conflict, &spec.merge_review) {
            (Some(_), _) => MERGE_BRIEF.to_string(),
            (None, Some(_)) => MERGE_REVIEW_BRIEF.to_string(),
            (None, None) => format!("{}.md", spec.kind),
        };
        let briefs = &self.config.briefs;
        let mut template = briefs.read(&name).map_err(failed)?;
        if matches!(spec.kind, JobKind::Build | JobKind::Fix)
            && spec.conflict.is_none()
            && spec.merge_review.is_none()
            && spec.repair.is_none()
        {
            let rules = crate::briefs::Briefs::from(briefs.shared.clone())
                .read(TESTS_BRIEF)
                .map_err(failed)?;
            template = format!("{}\n\n{template}", rules.trim_end());
        }
        // A first review leads with the code-review method, from the
        // shipped briefs alone; the review brief follows and wins (t-1210).
        if spec.kind == JobKind::Review && spec.conflict.is_none() && spec.merge_review.is_none() {
            let method = crate::briefs::Briefs::from(briefs.shared.clone())
                .read(CODE_REVIEW_BRIEF)
                .map_err(failed)?;
            template = format!("{}\n\n{template}", method.trim_end());
        }
        // A fix sent a finding that survived a fix is told to check what
        // that fix assumed, at the start of its findings, after all static
        // text; from the shipped briefs alone (t-1816).
        if spec.lane.fix_again {
            let method = crate::briefs::Briefs::from(briefs.shared.clone())
                .read(FIX_AGAIN_BRIEF)
                .map_err(failed)?;
            let section = format!("{}\n\n{{{{findings}}}}", method.trim_end());
            template = template.replacen("{{findings}}", &section, 1);
        }
        order.ending = Some(briefs.read(ENDING_BRIEF).map_err(failed)?);
        let mut spec = spec.clone();
        // What a merge says of its generated files: the static rules join
        // the brief's static text, only the list stays in the conflict.
        let generated = match spec.conflict.as_ref().map(|conflict| &conflict.generated) {
            Some(generated) if !generated.is_empty() => {
                let section = briefs.read(MERGE_GENERATED_BRIEF).map_err(failed)?;
                let (rules, list) = split_static(&section, GENERATED_LIST);
                put_rules(&mut template, rules);
                generated_section(list, generated)
            }
            _ => String::new(),
        };
        // The task section is static, so it joins the brief's static text
        // before its ending lines, not the ticket after them (t-1079).
        if spec.kind == JobKind::Questions && spec.ticket_kind == TicketKind::Task {
            let section = briefs.read(TASK_QUESTIONS_BRIEF).map_err(failed)?;
            let at = template.find(HOW_TO_END).unwrap_or(template.len());
            template.insert_str(at, &format!("{}\n\n", section.trim_end()));
        }
        order.restore = spec.lane.restore.clone();
        order.check_log = spec.lane.ci_log.clone();
        order.compact_window_tokens = spec.lane.compact_window_tokens;
        order.session_keep_days = spec
            .lane
            .restore
            .as_ref()
            .map(|_| self.config.session_keep_days);
        if let Some(failure) = &spec.repair {
            let redactor = super::super::output::Redactor::new(
                self.output_secrets()
                    .into_iter()
                    .chain(spec.token.iter().map(|t| t.0.clone())),
            )
            .map_err(|error| failed(error.to_string()))?;
            let output = check_output(&self.config.state, &failure.log, &redactor);
            let repair = briefs.read(REPAIR_BRIEF).map_err(failed)?;
            let (rules, details) = split_static(repair.trim_end(), REPAIR_FAILURE);
            // A placed repair on an unchecked head with no failed check on
            // record has none to show (t-1534).
            let none = failure.log.is_empty() && failure.tests.is_empty();
            let details = match none && failure.running.is_none() {
                true => String::new(),
                false => {
                    let mut named = failure.clone();
                    if job_log(&self.config.state, &named.log).is_err() {
                        named.log.clear();
                    }
                    redactor.text(&repair_section(details, &named, &output))
                }
            };
            // A repair that resumes the session that wrote the code is
            // sent the failure, what is new and how to end: it holds the
            // ticket and its own work already.
            if let Some(news) = &spec.lane.news {
                let end = fill(
                    how_to_end(&template),
                    &spec,
                    &self.config.base_branch,
                    &generated,
                );
                let section = match rules.is_empty() {
                    true => details,
                    false => format!("{}\n\n{details}", rules.trim_end()),
                };
                let skills = match spec.lane.skills.held {
                    true => String::new(),
                    false => skills_section(briefs, &spec.lane.skills)?,
                };
                order.prompt = Some(format!(
                    "{skills}{section}\n\n{}\n\n{end}",
                    resumed_brief(briefs, news)?.trim_end()
                ));
                return Ok(order);
            }
            // The static rules join the brief's static text, and the
            // failure follows the ticket (t-1079).
            put_rules(&mut template, rules);
            spec.brief = format!("{}\n\n{details}", spec.brief);
        }
        // A resumed node is sent its ask, its own input and how to end, with
        // what is new on the ticket in place of the ticket: the session read
        // the ticket and the repo docs already.
        if let Some(news) = &spec.lane.news {
            spec.brief = resumed_brief(briefs, news)?;
            spec.docs = String::new();
        }
        // The skills join the static text, ahead of the ticket's parts. A
        // resumed session that holds them is not sent them again.
        let skills = match spec.lane.news.is_some() && spec.lane.skills.held {
            true => String::new(),
            false => skills_section(briefs, &spec.lane.skills)?,
        };
        let base = &self.config.base_branch;
        order.prompt = Some(match skills.is_empty() {
            true => fill(&template, &spec, base, &generated),
            false => {
                let at = template.find("{{docs}}").unwrap_or(template.len());
                let (head, tail) = template.split_at(at);
                format!(
                    "{}{skills}{}",
                    fill(head, &spec, base, &generated),
                    fill(tail, &spec, base, &generated)
                )
            }
        });
        Ok(order)
    }

    /// Start the job `order` describes under `key`: write its job dir once,
    /// then start its supervisor. A job already started under `key` is kept.
    pub(crate) fn launch(&self, key: &str, order: &Order) -> Result<JobHandle, PortError> {
        check_key(key)?;
        if let Some(started) = self.find(key)? {
            return Ok(started);
        }
        let refused = &self.config.harness.refuse;
        refuse(order, refused, &format!("job {key}"))?;
        // A job that would reach `yardd` as admin is refused before its dir
        // is written, so nothing of it is left to start later.
        let tokened = order.token.is_some()
            || self.config.token.is_some()
            || order.env.iter().any(|(name, _)| name == "YARD_TOKEN");
        if tokened {
            self.api_url()?;
        }
        let dir = self.dir(key);
        if !dir.exists() {
            // Checked before the job dir exists: a resume that cannot start
            // leaves no inputs behind, so the fresh start under this key is
            // not bound to the resume's order.
            if let Some(from) = &order.resume {
                self.resumable(from, order)?;
            }
            self.write_order(key, order)?;
            if order.kind == JobKind::Helper {
                let policy = match &order.outputs {
                    Some(limits) => Some((
                        outputs::root_identity(&dir).map_err(io_failed(&dir))?,
                        limits.clone(),
                    )),
                    None => None,
                };
                self.output_roots
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(dir.clone(), policy);
            }
        }
        // The inputs on disk decide, whoever wrote them: the order a job dir
        // recorded is the one that runs, so the settings the worker reads back
        // from it to process the result are the ones the job ran with.
        let recorded = read(&dir.join(ORDER))?;
        let mut recorded: Option<Order> =
            recorded.and_then(|text| serde_json::from_str(&text).ok());
        // Older activation orders may contain a token in their environment.
        // Never use one recovered from a job directory.
        if let Some(recorded) = &mut recorded
            && recorded.kind == JobKind::Activation
        {
            recorded.env.retain(|(name, _)| name != "YARD_TOKEN");
        }
        // The token is not on disk: it comes with this launch, in the order
        // or, on another host, beside the API's address.
        let activation_token = order.token.clone();
        let token = order
            .token
            .clone()
            .or_else(|| self.config.token.clone().map(LaneToken));
        let order = recorded.as_ref().unwrap_or(order);
        refuse(order, refused, &format!("job {key}"))?;
        let kind = self.kind(key)?;
        // The atomic inputs already contain the remote log, report and exit.
        if kind == JobKind::Check
            && order
                .check
                .as_ref()
                .is_some_and(|check| check.first.is_some())
        {
            if let Some(token) = token {
                self.tokens
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(key.to_string(), token);
            }
            return Ok(JobHandle(key.to_string()));
        }
        let mut slot = None;
        let mut command = match (kind, &order.check) {
            (JobKind::Check, Some(check)) => {
                let rev = order.head.as_ref().map(|head| head.0.clone());
                let (cwd, check, paths) = self.ready_slot(key, order, check, rev.as_deref())?;
                slot = paths;
                let mut command = self.whole_check_command(key, &dir, &cwd, None, &check)?;
                self.tools_env(&mut command, &dir, &[]);
                command
            }
            (JobKind::Check, None) => {
                return Err(failed(format!("the order for check {key} has no check")));
            }
            _ => {
                // A model job's tool runs build too: the shared sccache server
                // is started outside its group first, as for a check.
                self.start_sccache(&order.worktree, &self.model_job_env(&order.env))?;
                self.model_command(kind, &dir, order)?
            }
        };
        command.env_remove("YARD_OUTPUT_DIR");
        if kind == JobKind::Helper && order.outputs.is_some() {
            command.env("YARD_OUTPUT_DIR", dir.join("out"));
        }
        // Only a check's token is kept, for its base run; a model job's runs
        // with it in its environment and nothing remembers it.
        if let (JobKind::Check, Some(token)) = (kind, &token) {
            let mut tokens = self.tokens.lock().unwrap_or_else(PoisonError::into_inner);
            tokens.insert(key.to_string(), token.clone());
        }
        // Activations use only their own token, never the host's lane token.
        let mut command = match kind {
            JobKind::Activation => {
                let mut command = command;
                if let Some(token) = &activation_token {
                    command.env("YARD_TOKEN", &token.0);
                    self.reach_as_lane(&mut command)?;
                } else {
                    command.env_remove("YARD_TOKEN");
                }
                command
            }
            // A helper holds no token, whatever the host's or the order's,
            // and nothing in its order's environment can give it one; nor a
            // job key, since it ends no ticket's job.
            // A helper started with `--slot`, or for a role on another
            // machine, holds the token minted for its own job, its key as
            // `YARD_JOB` for `yard slot run`, and a git that has no
            // yard-issued push credential (t-1224).
            JobKind::Helper if slot_helper(order) => {
                let token = token.as_ref().ok_or_else(|| {
                    failed(format!("helper {key} should hold a token and has none"))
                })?;
                let mut command = self.with_lane_token(command, Some(token))?;
                for (name, value) in helper_env_of(order) {
                    command.env(name, value);
                }
                for (name, value) in NO_PUSH {
                    command.env(name, value);
                }
                command.env("YARD_JOB", key);
                command.env("YARD_WORKTREE", &order.worktree);
                command
            }
            JobKind::Helper => {
                let mut command = self.with_lane_token(command, None)?;
                command.env_remove("YARD_JOB");
                for (name, value) in helper_env_of(order) {
                    command.env(name, value);
                }
                command
            }
            _ => self.with_lane_token(command, token.as_ref())?,
        };
        // A model job names itself to `yard job end` by its key.
        if !matches!(kind, JobKind::Activation | JobKind::Check | JobKind::Helper) {
            command.env("YARD_JOB", key);
            // Where `yard job end` finds the job's worktree: the caller's
            // directory is no evidence of it.
            command.env("YARD_WORKTREE", &order.worktree);
        }
        self.spawn_in_slot(&dir, command, slot)?;
        Ok(JobHandle(key.to_string()))
    }

    /// Leave a [`STOPPED`] tombstone under `key`, and under a check's base
    /// key, when nothing was ever launched there, then stop it as
    /// [`JobRunner::stop`] does: a launch handled later starts nothing.
    pub(crate) fn tombstone(&self, key: &str, kind: JobKind) -> Result<(), PortError> {
        check_key(key)?;
        if !self.dir(key).is_dir() {
            self.write_dir(key, |temp| {
                let kind_path = temp.join("kind");
                fs::write(&kind_path, kind.to_string()).map_err(io_failed(&kind_path))?;
                let findings = temp.join("findings");
                fs::write(&findings, "[]").map_err(io_failed(&findings))
            })?;
        }
        self.stop(key)
    }

    /// Lock the job dir, if no supervisor has, with [`STOPPED`], then end the
    /// job as stopped.
    pub(super) fn stop_run(&self, key: &str) -> Result<(), PortError> {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let dir = self.dir(key);
        let lock_path = dir.join("lock");
        if !lock_path.exists() {
            let n = COUNT.fetch_add(1, Ordering::Relaxed);
            let tag = format!("stop.{}.{n}", std::process::id());
            supervise::take_lock(&dir, &tag, STOPPED).map_err(io_failed(&lock_path))?;
        }
        let lock = read(&lock_path)?.ok_or_else(|| failed(format!("no lock under key {key}")))?;
        self.end(key, &lock, "stopped", "the job was stopped")
    }

    /// Stop a job and, for a check, its base run and the base checkout.
    pub(super) fn stop_job_and_base(&self, key: &str) -> Result<(), PortError> {
        self.stop_run(key)?;
        // The wait on a check that wanted a token has ended, so nothing else
        // would clear what says that it goes on.
        let marker = self.dir(key).join(TOKEN_LOST);
        if marker.exists() {
            remove_if_present(&self.dir(key).join(BASE_WAIT))?;
            remove_if_present(&marker)?;
        }
        // The dir went while it was stopped, or under the read of its kind:
        // nothing is left to stop.
        if self.kind_if_present(key)? != Some(JobKind::Check) {
            return Ok(());
        }
        // A check's base run goes with it. Claimed before any checkout is
        // made, so a start that comes later finds it stopped.
        let base = base_key(key);
        self.write_base_inputs(&base)?;
        self.stop_run(&base)?;
        self.await_base_start(&base);
        self.drop_base(key, &base)?;
        // So does its rerun, claimed the same way.
        let rerun = rerun_key(key);
        self.write_base_inputs(&rerun)?;
        self.stop_run(&rerun)?;
        // A start of it on another thread may be readying the slot's
        // checkout: the slot is not freed until that has ended.
        self.await_base_start(&rerun);
        // A split check's test job goes too, claimed the same way, and the
        // archive its build left with it.
        if self.builds_alone(key) {
            let test = super::super::split::test_key(key);
            if !self.dir(&test).exists() {
                self.write_base_inputs(&test)?;
            }
            self.stop_job_and_base(&test)?;
            self.forget_token(&test);
            self.drop_archive(key);
        }
        Ok(())
    }

    /// Stop the base run of a check, if one was started, and remove its
    /// checkout. A run that was started and outlived a restart, or a change
    /// that unset `check_tests`, must not be left running.
    pub(super) fn stop_base(&self, key: &str) -> Result<(), PortError> {
        let base = base_key(key);
        if !self.dir(&base).is_dir() {
            return Ok(());
        }
        self.stop_run(&base)?;
        self.await_base_start(&base);
        self.drop_base(key, &base)
    }

    /// Wait for a start of the base run `base` still running on its own
    /// thread: it may be checking out the slot's checkout, which must not
    /// change once the slot is freed for the next build.
    pub(super) fn await_base_start(&self, base: &str) {
        // `base` may be a rerun: both are registered in `SETUPS`.
        let dir = self.dir(base);
        let setup = SETUPS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&dir)
            .cloned();
        if let Some(setup) = setup {
            let mut state = setup.state.lock().unwrap_or_else(PoisonError::into_inner);
            state.waiting += 1;
            setup.done.notify_all();
            drop(
                setup
                    .done
                    .wait_while(state, |state| !state.finished)
                    .unwrap_or_else(PoisonError::into_inner),
            );
            SETUPS
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&dir);
        }
    }

    /// How long the model job `key` has left before its order's timeout,
    /// counted from when its supervisor took the job dir, its waits for build
    /// slots left out as [`slot_waits::allowed`] counts them: `None` when the
    /// order sets none, or the job dir holds no order or no lock.
    pub(super) fn time_left(&self, key: &str) -> Result<Option<Duration>, PortError> {
        let Some(limit) = self.job_timeout_ms(key)? else {
            return Ok(None);
        };
        let lock = self.dir(key).join("lock");
        let started = match fs::metadata(&lock).and_then(|meta| meta.modified()) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            started => started.map_err(io_failed(&lock))?,
        };
        let ran = started.elapsed().unwrap_or_default();
        let waited = slot_waits::total(&self.dir(key).join(slot_waits::DIR));
        let allowed = slot_waits::allowed(Duration::from_millis(limit), waited);
        Ok(Some(allowed.saturating_sub(ran)))
    }

    /// The timeout the order in the job dir `key` sets, in milliseconds.
    pub(super) fn job_timeout_ms(&self, key: &str) -> Result<Option<u64>, PortError> {
        let order = read(&self.dir(key).join(ORDER))?;
        let order: Option<Order> = order.and_then(|text| serde_json::from_str(&text).ok());
        Ok(order.and_then(|order| order.job_timeout_ms))
    }

    /// End the model job `key`, which ran past its timeout, as failed: mark
    /// its dir [`TIMED_OUT`] first, so a call that dies partway is taken up
    /// again by the next wait, then stop it as [`JobRunner::stop`] does.
    pub(super) fn time_out(&self, key: &str) -> Result<JobState, PortError> {
        let dir = self.dir(key);
        let marker = dir.join(TIMED_OUT);
        if !marker.exists() {
            let limit = self.job_timeout_ms(key)?.unwrap_or(0);
            let waited = slot_waits::total(&dir.join(slot_waits::DIR));
            let note = supervise::timeout_note(Duration::from_millis(limit), waited);
            let _ = supervise::append(&dir.join("stderr"), &format!("\n{note}"));
            supervise::write_atomic(&marker, &note).map_err(io_failed(&marker))?;
        }
        let lock = dir.join("lock");
        let lock = read(&lock)?.ok_or_else(|| failed(format!("no lock under key {key}")))?;
        self.end(key, &lock, "timeout", "the job ran past its timeout")?;
        Ok(JobState::Failed)
    }

    /// Whether the check `key` cannot start its next run because this runner
    /// lost its token in a restart: a run with none would fail to
    /// authenticate. Marks it [`TOKEN_LOST`]: its wait ends there, and goes
    /// on once the gate gives it a new token ([`JobRunner::give_token`]).
    /// One the gate gives none ends as failed with `token_lost`, and the
    /// conductor runs it again as a new job (D-497-1).
    fn token_missing(&self, key: &str) -> Result<bool, PortError> {
        let marker = self.dir(key).join(TOKEN_LOST);
        if !self.lost_token(key) {
            remove_if_present(&marker)?;
            return Ok(false);
        }
        fs::write(&marker, "").map_err(io_failed(&marker))?;
        Ok(true)
    }

    /// Wait for a check. A check that failed as a run (see [`CheckEnd`]) is
    /// run again once on the same head first (D-424-1): a rerun that passes
    /// makes the check succeed, its failed tests flaky. Of a rerun that
    /// fails, only the tests that failed again go on. Those run again on the
    /// base when the repo sets `check_tests` and the branch holds the base's
    /// head (a branch behind it gets no base run: it is stale, and the
    /// conductor merges the base in first): its result says which fail there
    /// too. A check killed at its timeout gets no rerun: it runs its failed
    /// tests and the ones still running at the kill on the base. A check that
    /// ended some other way gets neither. One that names no test, a build
    /// error for one, or that has no `check_tests` fails with no base run.
    /// Such a check also stops any base run left from before, so none keeps
    /// running or holds a checkout. A failed scan the log names counts as a
    /// name too, and scans alone get their base run on any branch.
    pub(super) fn wait_check(
        &self,
        key: &str,
        timeout: Duration,
    ) -> Result<Option<JobState>, PortError> {
        // Once a split check's test job started, the check's end is its.
        if let Some(test) = self.started_test(key) {
            return self.wait_check(&test, timeout);
        }
        let begun = Instant::now();
        let Some(ended) = self.supervised(key, timeout)? else {
            return Ok(None);
        };
        // Not a pass or a failure: its result reads as lost.
        if self.order_unread(key) {
            return Ok(Some(JobState::Failed));
        }
        if check_state(&ended) == JobState::Succeeded {
            return Ok(Some(JobState::Succeeded));
        }
        let end = CheckEnd::of(&ended);
        // A split check's build that fails is the check's failure: it is
        // not rerun, and takes no test slot (ci-throughput.md section 5).
        let failed = if end == CheckEnd::Failed && !self.builds_alone(key) {
            let rerun = rerun_key(key);
            if !self.dir(&rerun).join("lock").exists() {
                if self.token_missing(key)? {
                    return Ok(Some(JobState::Failed));
                }
                self.start_rerun(key, &rerun)?;
            }
            let left = timeout.saturating_sub(begun.elapsed());
            let Some(again) = self.supervised(&rerun, left)? else {
                return Ok(None);
            };
            // A rerun that passed without running a failed test (a
            // `check_tests` that matches none of them) leaves it failed.
            let failed = self.after_rerun(key)?.failed;
            if check_state(&again) == JobState::Succeeded && failed.is_empty() {
                // With no named tests, a build error is still a failed check,
                // not evidence that the check itself is flaky.
                let first_log = read(&self.dir(key).join("stdout"))?.unwrap_or_default();
                let no_named_report = self
                    .report(key)
                    .is_none_or(|report| report.failed().is_empty());
                if no_named_report
                    && crate::ports::job_runner::test_report::build_failed_output(&first_log)
                {
                    self.stop_base(key)?;
                    return Ok(Some(JobState::Failed));
                }
                self.stop_base(key)?;
                return Ok(Some(JobState::Succeeded));
            }
            failed
        } else {
            let (failed, running) = self.check_named(key)?;
            failed.into_iter().chain(running).collect()
        };
        // A failed scan goes to the base run by name too (t-1531).
        let scans_only = failed.is_empty();
        let mut failed = failed;
        failed.extend(self.check_scans(key)?);
        let no_base = self.config.check_tests.is_none();
        let ran = matches!(end, CheckEnd::Failed | CheckEnd::TimedOut);
        if failed.is_empty() || no_base || !ran {
            self.stop_base(key)?;
            return Ok(Some(JobState::Failed));
        }
        // A branch that lacks main's head is stale whatever failed: the
        // conductor merges main in and checks again before any base verdict,
        // so no base run is made for it (D-241-1).
        // Scans alone run on the base all the same: they take seconds, and a
        // repeat on the merge of main is repaired unless main fails it.
        // A group's check runs on the base too: its failure may go to a fix
        // with findings and no merge, which must know main's from its own
        // (D-1736-1).
        let lane = self.lane(key)?;
        if !scans_only
            && !self.recorded_check_order(key)?.compare_base
            && self
                .git_for(key)
                .lacks_base(&lane, &self.config.base_branch)?
        {
            self.stop_base(key)?;
            return Ok(Some(JobState::Failed));
        }
        let base = base_key(key);
        self.drop_interrupted_base(key)?;
        // A base run this runner started keeps going: it has its token.
        if !self.dir(&base).join("lock").exists() && self.token_missing(key)? {
            return Ok(Some(JobState::Failed));
        }
        let left = timeout.saturating_sub(begun.elapsed());
        if !self.start_base_within(key, &base, &failed, left)? {
            return Ok(None);
        }
        let left = timeout.saturating_sub(begun.elapsed());
        if self.supervised(&base, left)?.is_none() {
            return Ok(None);
        }
        self.drop_base(key, &base)?;
        Ok(Some(JobState::Failed))
    }
}

/// A brief's fixed part, framed, and the rest: `None` and the whole brief
/// for one that does not open with the fixed part.
pub(super) fn split_fixed(brief: &str) -> (Option<String>, String) {
    use crate::brief::{FIXED_CLOSE, FIXED_OPEN};
    match brief
        .starts_with(FIXED_OPEN)
        .then(|| brief.find(FIXED_CLOSE))
        .flatten()
    {
        Some(at) => {
            let end = at + FIXED_CLOSE.len();
            (Some(brief[..end].to_string()), brief[end..].to_string())
        }
        None => (None, brief.to_string()),
    }
}
