//! The [`JobRunner`] port as the live runner serves it.

use super::*;

impl JobRunner for LiveJobRunner {
    fn scrub_handoff(&self, key: &str, form: &str) -> Result<String, PortError> {
        check_key(key)?;
        super::super::builtin::scrub_handoff(&self.dir(key), form)
            .map_err(|_| failed("the job's supervisor cannot scrub its handoff".into()))
    }
    fn ended_session_events(
        &self,
        key: &str,
        from: u64,
    ) -> Result<Option<(Vec<serde_json::Value>, bool)>, PortError> {
        check_key(key)?;
        let dir = self.dir(key);
        let ended = dir.join("exit").is_file();
        let (lines, eof, partial) =
            super::super::builtin::read_events_with_partial(&dir, from, crate::worker::LOG_BATCH)
                .map_err(|_| failed("cannot read the job's session log".into()))?;
        Ok(Some((lines, ended && eof && !partial)))
    }
    fn pick(&self, spec: &JobSpec) -> Option<Pick> {
        self.pick_entry(spec)
    }

    fn check_command(&self) -> Option<Vec<String>> {
        let check = self.check_order();
        Some(
            std::iter::once(check.check)
                .chain(check.check_env)
                .collect(),
        )
    }

    fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
        check_key(key)?;
        if let Some(started) = self.find(key)? {
            return Ok(started);
        }
        // Checked on every launch, also when a dir is left from a failed start
        // with no lock: that dir may be older than the tier now set.
        let order = self.prepare(spec)?;
        self.launch(key, &order)
    }

    fn rerun_check(
        &self,
        key: &str,
        spec: &JobSpec,
        first: &super::super::CheckRerun,
    ) -> Result<JobHandle, PortError> {
        check_key(key)?;
        if let Some(started) = self.find(key)? {
            return Ok(started);
        }
        let mut order = self.prepare(spec)?;
        if let Some(check) = &mut order.check {
            check.first = Some(first.clone());
            check.phase = None;
        }
        self.launch(key, &order)
    }

    /// A job exists once its supervisor, or a stop, has taken the job dir's
    /// lock.
    fn ends_through_tool(&self, _kind: JobKind) -> bool {
        self.through_tool
    }

    fn reads_result(&self, kind: JobKind) -> bool {
        self.through_tool || !crate::conductor::ends_only_through_tool(kind)
    }

    fn can_resume(&self, job: &JobHandle) -> bool {
        self.resumable_id(&job.0).is_ok()
    }

    fn recorded_lost(&self, job: &JobHandle) -> bool {
        read(&self.dir(&job.0).join("exit"))
            .ok()
            .flatten()
            .is_some_and(|exit| exit.trim() == supervise::LOST)
    }

    fn supervisor_gone(&self, key: &str) -> bool {
        let dir = self.dir(key);
        let Ok(Some(lock)) = read(&dir.join("lock")) else {
            return false;
        };
        let lock = lock.trim();
        !lock.is_empty()
            && lock != STOPPED
            && read(&dir.join("exit"))
                .ok()
                .is_some_and(|exit| exit.is_none())
            && !super::process::alive(lock)
            // The supervisor may have written its exit after the first read
            // and before the liveness check observed it had ended.
            && read(&dir.join("exit"))
                .ok()
                .is_some_and(|exit| exit.is_none())
    }

    fn same_harness(&self, job: &JobHandle, model: &str) -> bool {
        let Some(was) = ordered_harness(&self.dir(&job.0)) else {
            return true;
        };
        self.config
            .harness
            .serving(model)
            .is_none_or(|now| now.name == was.name)
    }

    fn finished_at(&self, job: &JobHandle) -> Option<crate::types::Timestamp> {
        let modified = fs::metadata(self.dir(&job.0).join("exit"))
            .ok()?
            .modified()
            .ok()?;
        let millis = modified
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_millis();
        i64::try_from(millis).ok().map(crate::types::Timestamp)
    }

    /// A new job under `key` that resumes `from`'s harness session
    /// with `prompt`. It is a job of `spec`'s kind in every other way: its
    /// model, findings and timeout come from `spec`.
    fn resume(
        &self,
        key: &str,
        from: &JobHandle,
        spec: &JobSpec,
        prompt: &str,
    ) -> Result<JobHandle, PortError> {
        check_key(key)?;
        if let Some(started) = self.find(key)? {
            return Ok(started);
        }
        let mut order = self.prepare(spec)?;
        // A lane's resume has its prompt from `prepare`.
        if spec.lane.news.is_none() {
            order.prompt = Some(prompt.to_string());
        }
        order.resume = Some(from.0.clone());
        // A resumed session keeps the system prompt it started with.
        order.system = None;
        self.launch(key, &order)
    }

    fn find(&self, key: &str) -> Result<Option<JobHandle>, PortError> {
        check_key(key)?;
        let found = self.dir(key).join("lock").exists();
        Ok(found.then(|| JobHandle(key.to_string())))
    }

    /// Stops it as a lost job is stopped (see the module docs): a model job
    /// is asked to stop on its `ctl` first.
    ///
    /// A job dir with no lock may have a supervisor on its way that has not
    /// locked yet. The stop takes the lock first, with [`STOPPED`] in it, so
    /// that supervisor exits with [`LOCKED`] and never runs the job. A
    /// supervisor that wins the race is stopped as usual. With no job dir no
    /// supervisor was started: its inputs are written before.
    fn stop(&self, key: &str) -> Result<(), PortError> {
        check_key(key)?;
        if !self.dir(key).is_dir() {
            return Ok(());
        }
        // The token is forgotten after the base checkout is removed, which
        // runs git as the lane.
        let stopped = self.stop_job_and_base(key);
        self.forget_token(key);
        stopped
    }

    fn splits_checks(&self) -> bool {
        self.config.check_split.is_some()
    }

    fn awaits_test(&self, job: &JobHandle) -> bool {
        check_key(&job.0).is_ok() && self.build_awaits_test(&job.0)
    }

    fn test_slot_of(&self, job: &JobHandle) -> Option<u32> {
        check_key(&job.0).ok()?;
        self.running_test_slot(&job.0)
    }

    fn start_test(
        &self,
        job: &JobHandle,
        slot: u32,
        threads: Option<u32>,
    ) -> Result<(), PortError> {
        check_key(&job.0)?;
        self.start_test_job(&job.0, slot, threads)
    }

    fn needs_token(&self, job: &JobHandle) -> bool {
        check_key(&job.0).is_ok() && self.wants_token(&job.0)
    }

    fn give_token(&self, job: &JobHandle, token: LaneToken) -> Result<(), PortError> {
        check_key(&job.0)?;
        self.take_token(&job.0, token)
    }

    fn wait(&self, job: &JobHandle) -> Result<JobState, PortError> {
        loop {
            if let Some(state) = self.wait_for(job, Duration::from_secs(3600))? {
                return Ok(state);
            }
        }
    }

    fn wait_for(&self, job: &JobHandle, timeout: Duration) -> Result<Option<JobState>, PortError> {
        let key = job.0.as_str();
        check_key(key)?;
        let kind = self.kind(key)?;
        if kind == JobKind::Check {
            let state = self.wait_check(key, timeout)?;
            // A split check's build that passed keeps its token and archive
            // for the test job the gate starts next.
            if state == Some(JobState::Succeeded) && self.build_awaits_test(key) {
                return Ok(state);
            }
            // One that wants a new token has not ended: it keeps its archive
            // and its `base-wait`, and goes on once it has one.
            if state.is_some() && self.marked_token_lost(key) {
                return Ok(state);
            }
            if state.is_some() {
                self.forget_token(key);
                self.forget_token(&super::super::split::test_key(key));
                self.drop_archive(key);
                // The wait covers both halves of a split check and any base run.
                for key in [key.to_string(), super::super::split::test_key(key)] {
                    remove_if_present(&self.dir(&key).join(BASE_WAIT))?;
                }
            }
            return Ok(state);
        }
        // The supervisor holds the job to its limit. A job it marked timed
        // out fails; so does one still running past the limit, for a
        // supervisor that died. One that ended within it keeps its end,
        // however late it is seen.
        if self.dir(key).join(TIMED_OUT).exists() {
            return self.time_out(key).map(Some);
        }
        let timeout = if read(&self.dir(key).join("exit"))?.is_some() {
            timeout
        } else {
            self.time_left(key)?
                .map_or(timeout, |left| timeout.min(left))
        };
        let ended = match self.ended_record(key, timeout)? {
            None => None,
            Some(Err(state)) => return Ok(Some(state)),
            Some(Ok(record)) => Some(record),
        };
        let Some(record) = ended else {
            // A recorded exit means execution ended; only cleanup is pending.
            // Its deadline must not turn the already recorded outcome into a timeout.
            if read(&self.dir(key).join("exit"))?.is_some() {
                return Ok(None);
            }
            return match self.time_left(key)? {
                Some(Duration::ZERO) => self.time_out(key).map(Some),
                _ => Ok(None),
            };
        };
        if self.dir(key).join(TIMED_OUT).exists() {
            return self.time_out(key).map(Some);
        }
        Ok(Some(record_state(kind, record.as_ref())))
    }

    /// A model job's supervisor is reached on its `ctl`; a check takes no
    /// message, and a host with `send_mid_run` false takes none.
    fn send(&self, job: &JobHandle, text: &str) -> Result<harness::Sent, PortError> {
        let key = job.0.as_str();
        check_key(key)?;
        if !self.send_mid_run || self.kind(key)? == JobKind::Check {
            return Ok(harness::Sent::Ended);
        }
        builtin::send(&self.dir(key), text).map_err(|e| failed(format!("send to {key}: {e}")))
    }

    /// A model job's total so far, from what its supervisor has written:
    /// the record once the job has ended, else the usage of the turns so
    /// far. `None` for a check and while no turn has reported any.
    fn reported_tokens(&self, job: &JobHandle) -> Result<Option<u64>, PortError> {
        let key = job.0.as_str();
        check_key(key)?;
        if self.kind(key)? == JobKind::Check {
            return Ok(None);
        }
        let dir = self.dir(key);
        Ok(match builtin::read_record(&dir) {
            Some(record) => tokens(&record).ok().flatten(),
            None => builtin::tokens_so_far(&dir),
        })
    }

    /// With the environment of the job's order, so it asks the hub of the
    /// same `FIBER_HOME` the job did.
    fn hub_answers(&self, job: &JobHandle, within: Duration) -> Result<bool, PortError> {
        let key = job.0.as_str();
        check_key(key)?;
        let order = read(&self.dir(key).join(ORDER))?
            .ok_or_else(|| failed(format!("no job under key {key}")))?;
        let order: Order =
            serde_json::from_str(&order).map_err(|e| failed(format!("order of {key}: {e}")))?;
        Ok(harness::fiber::answers::answers(&order.env, within))
    }

    fn stop_session(
        &self,
        job: &JobHandle,
        session: &str,
        within: Duration,
    ) -> Result<SessionStop, PortError> {
        let key = job.0.as_str();
        check_key(key)?;
        let order = read(&self.dir(key).join(ORDER))?
            .ok_or_else(|| failed(format!("no job under key {key}")))?;
        let order: Order =
            serde_json::from_str(&order).map_err(|e| failed(format!("job {key}: order: {e}")))?;
        let stop = harness::fiber::stop::stop(&order.env, session, within);
        if let Some(note) = end_fiber(&self.dir(key)) {
            let _ = supervise::append(&self.dir(key).join("stderr"), &format!("\nyard: {note}\n"));
        }
        let usage = stop.usage;
        Ok(SessionStop {
            stopped: stop.stopped,
            input_tokens: usage.map(|u| u.input),
            output_tokens: usage.map(|u| u.output),
            cache_read_tokens: usage.map(|u| u.cache_read),
            cache_write_tokens: usage.map(|u| u.cache_write),
        })
    }

    fn compactions_confirmed(
        &self,
        job: &JobHandle,
        ended: bool,
    ) -> Result<Option<u32>, PortError> {
        let key = job.0.as_str();
        check_key(key)?;
        if self.kind(key)? == JobKind::Check {
            return Ok(None);
        }
        let events = read(&self.dir(key).join(builtin::EVENTS))?.unwrap_or_default();
        Ok(Some(compactions::in_events(&events, ended)))
    }

    fn result(&self, job: &JobHandle) -> Result<JobResult, PortError> {
        let key = job.0.as_str();
        check_key(key)?;
        let kind = self.kind(key)?;
        let dir = self.dir(key);
        let failed_launch = |log: &str| JobResult {
            log: dir.join(log).display().to_string(),
            tokens: None,
            usage: Usage::default(),
            output: JobOutput::None,
            errors: None,
            cut: false,
        };
        // A run whose supervisor could not build the secret remover saved
        // no output: the result is that error, so yardd alerts the chief.
        let mut runs = vec![key.to_string()];
        if kind == JobKind::Check {
            runs.extend([rerun_key(key), base_key(key)]);
        }
        if runs
            .iter()
            .any(|run| self.dir(run).join(supervise::REMOVER_FAILED).exists())
        {
            return Err(failed(crate::values::redact::RemoverFailed.to_string()));
        }
        // A split check's result is its test job's, with its build's
        // measure.
        if kind == JobKind::Check
            && let Some(test) = self.started_test(key)
        {
            let mut result = self.result(&JobHandle(test))?;
            result.usage.build = self.check_measure(key);
            return Ok(result);
        }
        // Never a failure of the change: it runs again.
        if kind == JobKind::Check && self.order_unread(key) {
            return Ok(JobResult {
                output: JobOutput::lost_check(),
                ..failed_launch("stdout")
            });
        }
        if kind == JobKind::Check {
            let AfterRerun {
                mut failed,
                mut flaky,
                log,
            } = self.after_rerun(key)?;
            let remote_first = self
                .recorded_order(key)?
                .and_then(|order| order.check)
                .and_then(|check| check.first);
            // A machine failure is not a local flake. Only the local attempt's
            // exit may drive flake policy or a local FlakeSeen sighting.
            if remote_first.is_some() {
                flaky.clear();
            }
            let remote = remote_first.is_some();
            let log = match remote_first {
                Some(first) => {
                    let local =
                        read(&self.dir(&rerun_key(key)).join("stdout"))?.unwrap_or_default();
                    let combined = format!(
                        "=== Check machine ===\n{}\n\n=== Local rerun ===\n{local}",
                        first.log
                    );
                    let path = log.with_file_name(MACHINE_LOG);
                    supervise::write_atomic(&path, &combined).map_err(io_failed(&path))?;
                    path
                }
                None => log,
            };
            failed.extend(self.check_scans(key)?);
            let running = self.check_named(key)?.1;
            // With no `check_tests` there is no base run, so none fails there.
            // A base run killed at its timeout fails the tests it names as
            // still running too.
            let (on_base, base_timed_out) = match self.config.check_tests {
                Some(_) => {
                    let base = base_key(key);
                    let (mut on_base, running) = self.check_named(&base)?;
                    on_base.extend(running);
                    let base_log = read(&self.dir(&base).join("stdout"))?.unwrap_or_default();
                    on_base.extend(failed_scans(&base_log));
                    (on_base, self.timed_out_check(&base)?)
                }
                None => (Vec::new(), false),
            };
            // A base run killed at its timeout: every test it names is
            // failing on main, whether or not the branch's log named it.
            let failed_on_base = match base_timed_out {
                true => on_base,
                false => failed
                    .iter()
                    .chain(&running)
                    .filter(|test| on_base.contains(test))
                    .cloned()
                    .collect(),
            };
            let exit_dir = if remote {
                self.dir(&rerun_key(key))
            } else {
                dir.clone()
            };
            let exit = read(&exit_dir.join("exit"))?
                .unwrap_or_default()
                .trim()
                .to_string();
            return Ok(JobResult {
                log: log.display().to_string(),
                tokens: None,
                usage: Usage {
                    build: self.check_measure(key),
                    failure: (exit != "0").then(|| exit.clone()),
                    ..Usage::default()
                },
                errors: None,
                cut: false,
                output: JobOutput::Check {
                    failed,
                    failed_on_base,
                    exit,
                    flaky,
                    running,
                    base_timed_out,
                    token_lost: dir.join(TOKEN_LOST).exists(),
                    test_report: self.report_problem(key)?,
                },
            });
        }
        // The runner a job's usage is recorded under: the harness its record
        // names, else the one its order picked, so a job that left no
        // record still says which runner wrote it.
        let picked = ordered_harness(&dir);
        // Measured once the session is over, whatever its end: a stopped or
        // timed out job leaves its build output as a finished one does.
        let worktree_build_mb = super::worktree_build::measured(&dir);
        let named = |mut usage: Usage| {
            if usage.harness.is_none() {
                usage.harness = picked.as_ref().map(|picked| picked.name.clone());
            }
            usage.worktree_build_mb = worktree_build_mb;
            usage
        };
        let ended = self.ended_record(key, Duration::ZERO)?;
        if ended.is_some() && kind == JobKind::Helper {
            let policy = self
                .output_roots
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get(&dir)
                .cloned();
            let collect = match policy {
                Some(Some((identity, limits))) => Some((limits, Some(identity))),
                Some(None) => None,
                None => fs::read_to_string(dir.join(ORDER))
                    .ok()
                    .and_then(|text| serde_json::from_str::<Order>(&text).ok())
                    .and_then(|order| order.outputs)
                    .map(|limits| (limits, None)),
            };
            if let Some((limits, expected)) = collect
                && let Err(error) = outputs::finish(&dir, &limits, expected)
            {
                eprintln!("could not publish helper output manifest: {error}");
            }
        }
        let record = match ended {
            None => return Err(failed(format!("job {key} has not ended"))),
            Some(Err(_)) => {
                let mut result = failed_launch("stderr");
                let exit = read(&dir.join("exit"))?;
                let exit = exit
                    .as_deref()
                    .map(str::trim)
                    .filter(|exit| !exit.is_empty());
                result.cut = exit == Some(supervise::LOST);
                // A stopped, timed out or lease-lost job still has the turns
                // it ran: its supervisor kept them in the record. One whose
                // supervisor died before writing the record has them in its
                // session log.
                if let Some(record) = builtin::read_record(&dir) {
                    result.tokens = tokens(&record).ok().flatten();
                    result.usage = usage(&record);
                } else if let Some(used) = builtin::usage_so_far(&dir) {
                    result.tokens = used.input.checked_add(used.output);
                    result.usage = logged_usage(&used, picked.as_ref());
                }
                result.usage = named(result.usage);
                // How the harness ended: `timeout` when this runner stopped
                // it past its limit (its supervisor then writes `stopped`),
                // else as its supervisor wrote it: `timeout`, `exit <n>`,
                // `signal`, `lost` or `stopped`.
                let failure = match read(&dir.join(TIMED_OUT))? {
                    Some(_) => "timeout",
                    None => exit.unwrap_or(supervise::LOST),
                };
                result.usage.failure = Some(failure.to_string());
                return Ok(result);
            }
            Some(Ok(record)) => record,
        };
        let timed_out = read(&dir.join(TIMED_OUT))?;
        let record = record.as_ref();
        let kept = record.and_then(text).unwrap_or_default();
        let kept = match &timed_out {
            Some(note) => format!("{kept}\n{note}"),
            None => kept.to_string(),
        };
        // A format run that failed at the job's end says so in its last line.
        let kept = match super::super::format::read_note(&dir) {
            Some(note) => format!("{kept}\n{note}"),
            None => kept,
        };
        let kept = super::super::output::Redactor::new(self.output_secrets())
            .map_err(|error| failed(error.to_string()))?
            .text(&kept);
        // Through a temp file renamed into place: a concurrent `result` or a
        // worker's `fetch` never sees `text` cut short.
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let n = COUNT.fetch_add(1, Ordering::Relaxed);
        let temp = dir.join(format!(".text.{}.{n}.tmp", std::process::id()));
        fs::write(&temp, &kept).map_err(io_failed(&temp))?;
        let log = dir.join("text");
        fs::rename(&temp, &log).map_err(io_failed(&log))?;
        let output = match record
            .and_then(|r| r.pointer("/yard/deniedEnding"))
            .and_then(|v| serde_json::from_value::<(String, String)>(v.clone()).ok())
        {
            Some((command, reason)) => Some(JobOutput::DeniedEnding {
                command,
                reason,
                reading: (timed_out.is_none()
                    && kind == JobKind::Verify
                    && record_state(kind, record) == JobState::Succeeded)
                    .then(|| host_reading(&self.config.worktrees)),
            }),
            None => match record_state(kind, record) {
                // Read here, on the host that ran the verify, as for a blocked
                // job: the `environment` park it leads to shows it. Its findings
                // are in its form, which yardd holds, so any verify that ended
                // well takes the reading.
                JobState::Succeeded if timed_out.is_none() && kind == JobKind::Verify => {
                    Some(JobOutput::Reading {
                        reading: host_reading(&self.config.worktrees),
                    })
                }
                _ => None,
            },
        };
        // The supervisor ended clean, yet its harness may not have: a
        // timeout, a cut, an idle kill, a limit or a harness's exit code.
        let cut = record.is_some_and(builtin::cut_in);
        let failure = match &timed_out {
            Some(_) => Some("timeout".to_string()),
            None => record.and_then(builtin::failure_in),
        };
        Ok(JobResult {
            log: log.display().to_string(),
            tokens: record.and_then(|record| tokens(record).ok().flatten()),
            usage: Usage {
                failure,
                ..named(record.map(usage).unwrap_or_default())
            },
            output: output.unwrap_or(JobOutput::None),
            // The harness's error or limit message is in `stderr` alone; the job's text never holds it.
            errors: dir
                .join("stderr")
                .is_file()
                .then(|| dir.join("stderr").display().to_string()),
            cut,
        })
    }
}
