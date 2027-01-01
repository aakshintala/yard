//! The runner's job watching and results: the thread that waits on a job
//! and sends `ended`, and what `result`, `events` and `tokens` read back.

use crate::values::redact::RemoverFailed;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::sync::{Arc, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use super::{Answer, LOCK_WAIT, Runner, TOKEN_RETRY, link_version, token_held};
use crate::ports::PortError;
use crate::ports::job_runner::live::{BASE_SUFFIX, BASE_WAIT, check_key};
use crate::ports::job_runner::{
    JobHandle, JobKind, JobOutput, JobResult, JobRunner, JobState, split, supervise,
};
use crate::worker::protocol::{
    Ended, EventLines, FILES, JobDirState, JobFile, Message, RERUN_LOG, SessionFacts,
};
use crate::worker::{failed, files_key, job_file, key_kind, key_ticket};

/// How recent a check's `exit` must be for a check with no `base-wait` file
/// to be taken as still waited on when the runner starts.
const UNMARKED_WINDOW: Duration = Duration::from_secs(600);

impl Runner {
    /// Wait on every job that is running, pending or lost and that no thread of
    /// this process waits on: one that started before this process did. A
    /// pending one may have a supervisor on its way, and `watch` waits for
    /// its lock.
    /// A check launched before the `base-wait` file existed has none, so a
    /// runner upgraded after its shell ended and before its base run's dir
    /// exists would count it ended and let the GC take its version. A failed
    /// check with a link, no base run and an `exit` written within
    /// [`UNMARKED_WINDOW`] is given the file, and so waited on again; the
    /// wait removes it. An older one had its wait end long since.
    pub(crate) fn adopt_unmarked_checks(&self) {
        let Ok(entries) = fs::read_dir(&self.config.state) else {
            return;
        };
        for entry in entries.flatten() {
            let Some(key) = entry.file_name().to_str().map(str::to_string) else {
                continue;
            };
            let dir = entry.path();
            let exit = dir.join("exit");
            let recent = fs::metadata(&exit)
                .and_then(|meta| meta.modified())
                .ok()
                .and_then(|at| SystemTime::now().duration_since(at).ok())
                .is_some_and(|age| age < UNMARKED_WINDOW);
            let failed = fs::read_to_string(&exit).is_ok_and(|text| text.trim() != "0");
            if key_ticket(&key).is_some()
                && key_kind(&key) == Some(JobKind::Check)
                && dir.is_dir()
                && recent
                && failed
                && link_version(&dir).is_some()
                && !dir.join(BASE_WAIT).exists()
                && !self
                    .config
                    .state
                    .join(format!("{key}{BASE_SUFFIX}"))
                    .exists()
            {
                let _ = fs::write(dir.join(BASE_WAIT), "");
            }
        }
    }

    pub(super) fn watch_unfinished(self: &Arc<Runner>) {
        for job in self.jobs() {
            // A lost one is waited on too: the wait writes its `exit` as
            // `lost` and sends `finished`.
            let unfinished = matches!(
                job.state,
                JobDirState::Running | JobDirState::Pending | JobDirState::Lost
            );
            if unfinished && key_kind(&job.key).is_some() {
                self.watch_in_thread(&job.key);
            }
            // A split check's test job is waited on under its check's key,
            // whose own job dir ended with the build.
            if (unfinished || self.config.state.join(&job.key).join(BASE_WAIT).is_file())
                && let Some(check) = job.key.strip_suffix(split::TEST_SUFFIX)
                && key_kind(check) == Some(JobKind::Check)
            {
                self.watch_in_thread(check);
            }
        }
    }

    /// Start a thread that waits on `key`, unless one already does.
    pub(super) fn watch_in_thread(self: &Arc<Runner>, key: &str) {
        if !self.lock_watching().insert(key.to_string()) {
            return;
        }
        let runner = self.clone();
        let key = key.to_string();
        std::thread::spawn(move || {
            runner.watch(&key);
            runner.lock_watching().remove(&key);
        });
    }

    /// Wait for the job under `key` to end and send `ended` to every worker
    /// connected then. A job dir with no lock yet gets [`LOCK_WAIT`] for its
    /// supervisor to take it.
    fn watch(&self, key: &str) {
        let dir = self.config.state.join(key);
        let until = Instant::now() + LOCK_WAIT;
        while !dir.join("lock").exists() && !dir.join("exit").exists() {
            if Instant::now() >= until {
                eprintln!("yard runner: {key} has no supervisor to wait on");
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let handle = JobHandle(key.to_string());
        // A job whose token file could not be removed has not ended, with or
        // without an `exit`: the wait keeps trying the removal, and `ended`
        // reads `None` meanwhile. It is asked again until it answers, so a
        // removal another consumer made first still sends `ended`.
        let ended = loop {
            let ended = self
                .live(key)
                .wait(&handle)
                .and_then(|_| self.ended(key))
                .transpose();
            match ended {
                None => std::thread::sleep(TOKEN_RETRY),
                Some(Err(error)) if token_held(&dir) => {
                    eprintln!("yard runner: waiting on {key}: {error}; trying again");
                    std::thread::sleep(TOKEN_RETRY);
                }
                Some(ended) => break ended,
            }
        };
        // No `ended` for a failure: yardd asks with `result`, which fails
        // the same way and says why. A check whose shell has ended is the
        // exception: its wait fails only after that, starting its rerun or
        // base run, and a failure there would leave it running in yardd for
        // good (t-1032). It ends failed, its log saying why.
        // Nor is a remover that could not be built a check's own failure:
        // yardd is to hear the error, and alert the chief.
        let ended = match ended {
            Err(error)
                if self.check_exited(key)
                    && !error.to_string().contains(&RemoverFailed.to_string()) =>
            {
                Ok(self.failed_after_exit(key, &error))
            }
            ended => ended,
        };
        match ended {
            Ok(ended) => {
                let message = Message::Ended {
                    key: key.to_string(),
                    ended,
                };
                let peers = self.lock_peers().clone();
                for peer in peers {
                    peer.send(&message);
                }
            }
            Err(error) => eprintln!("yard runner: waiting on {key}: {error}"),
        }
    }

    /// How the job under `key` ended, or `None` while it runs.
    pub(crate) fn ended(&self, key: &str) -> Result<Option<Ended>, PortError> {
        let runner = self.live(key);
        let handle = JobHandle(key.to_string());
        let Some(state) = runner.wait_for(&handle, Duration::ZERO)? else {
            return Ok(None);
        };
        let result = runner.result(&handle)?;
        let log = self
            .log_name(key, &result.log)
            .ok_or_else(|| failed(format!("job {key}: {} is not a job file", result.log)))?;
        Ok(Some(self.ended_with(key, state, log, result)))
    }

    /// Which of [`FILES`] the log at `path`, of the job under `key`, is.
    fn log_name(&self, key: &str, path: &str) -> Option<&'static str> {
        let path = Path::new(path);
        if job_file(&self.config.state, key, RERUN_LOG).as_deref() == Some(path) {
            return Some(RERUN_LOG);
        }
        if job_file(&self.config.state, key, "stdout").as_deref() == Some(path) {
            return Some("stdout");
        }
        let name = path.file_name()?.to_str()?;
        FILES.into_iter().find(|file| *file == name)
    }

    /// Whether `key` is a check whose own shell has ended: its `exit` is
    /// written.
    fn check_exited(&self, key: &str) -> bool {
        key_kind(key) == Some(JobKind::Check)
            && self
                .config
                .state
                .join(files_key(&self.config.state, key))
                .join("exit")
                .exists()
    }

    /// The end of a check whose shell ended but whose wait then failed with
    /// `error`, as its rerun or base run could not be started or waited on:
    /// it failed. The error is added to its log, and both the check's and
    /// its split test's `base-wait` files go, so they can be removed. Its result
    /// is what the runner can still read, else a lost check's.
    fn failed_after_exit(&self, key: &str, error: &PortError) -> Ended {
        eprintln!("yard runner: waiting on {key} after it ended: {error}; it failed");
        let dir = self.config.state.join(key);
        let stdout = self
            .config
            .state
            .join(files_key(&self.config.state, key))
            .join("stdout");
        let result = self
            .live(key)
            .result(&JobHandle(key.to_string()))
            .unwrap_or_else(|_| JobResult {
                log: stdout.display().to_string(),
                tokens: None,
                usage: Default::default(),
                // Nothing says the change is at fault: it runs again.
                output: match key_kind(key) {
                    Some(JobKind::Check) => JobOutput::lost_check(),
                    _ => JobOutput::None,
                },
                errors: None,
                cut: false,
            });
        let log_name = self.log_name(key, &result.log).unwrap_or("stdout");
        // Once: asked again by `result`, the line is not added twice.
        let noted = self.config.state.join(files_key(&self.config.state, key));
        let noted = noted.join("wait-failed");
        if fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&noted)
            .is_ok()
            && let Ok(mut log) = fs::OpenOptions::new()
                .append(true)
                .create(true)
                .open(&result.log)
        {
            let _ = writeln!(
                log,
                "\nyard: the check ended, but waiting on it after failed: {error}"
            );
        }
        let _ = fs::remove_file(dir.join(BASE_WAIT));
        let _ = fs::remove_file(self.config.state.join(split::test_key(key)).join(BASE_WAIT));
        self.ended_with(key, JobState::Failed, log_name, result)
    }

    /// The `ended` of `key` in `state`, with `log` and `result`, and its
    /// `exit` and files as its dir holds them.
    fn ended_with(&self, key: &str, state: JobState, log: &str, result: JobResult) -> Ended {
        let exit = files_key(&self.config.state, key);
        let exit = match &result.output {
            // One whose files could not be read is lost, whatever it exited.
            JobOutput::Check { exit, .. } if exit == supervise::LOST => exit.clone(),
            _ => fs::read_to_string(self.config.state.join(exit).join("exit")).unwrap_or_default(),
        };
        let files = FILES
            .iter()
            .filter(|name| **name != RERUN_LOG || log == RERUN_LOG)
            .filter_map(|name| {
                let path = job_file(&self.config.state, key, name)?;
                let meta = fs::metadata(path).ok().filter(|meta| meta.is_file())?;
                Some(JobFile {
                    name: name.to_string(),
                    bytes: meta.len(),
                })
            })
            .collect();
        Ended {
            state,
            exit: exit.trim().to_string(),
            log: log.to_string(),
            tokens: result.tokens,
            usage: result.usage,
            output: result.output,
            cut: result.cut,
            files,
            manifest: self.output_manifest(key),
        }
    }

    pub(super) fn output_manifest(
        &self,
        key: &str,
    ) -> Option<crate::ports::job_runner::live::outputs::Manifest> {
        let dir = self.config.state.join(key);
        if !matches!(
            self.output_roots
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get(&dir),
            Some(Some(_))
        ) {
            return None;
        }
        fs::read(dir.join(crate::ports::job_runner::live::outputs::MANIFEST))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
    }

    /// The whole lines of the job's `events.jsonl` from line `from` on: at
    /// least one, and no more once `max` bytes are read. A line still being
    /// written, with no newline yet, is left for the next call until exit.
    pub(crate) fn events(&self, key: &str, from: u64, max: u64) -> Result<Answer, PortError> {
        check_key(key)?;
        let dir = self.config.state.join(key);
        // Check before reading: an exit observed afterwards could race a
        // final append after the reader reached EOF.
        let ended = dir.join("exit").is_file();
        let (lines, eof, partial) =
            crate::ports::job_runner::builtin::read_events_with_partial(&dir, from, max)
                .map_err(|error| failed(format!("events {key}: {error}")))?;
        serde_json::to_value(EventLines {
            lines,
            eof,
            partial,
            ended,
        })
        .map(Answer::Value)
        .map_err(|e| failed(e.to_string()))
    }

    /// Wait on `key` again once the thread that waited on it before has
    /// left: a check's build ended its first wait, and the wait that follows
    /// the test job sends `ended` for the whole check.
    pub(super) fn watch_again(self: &Arc<Runner>, key: &str) {
        let until = Instant::now() + LOCK_WAIT;
        while self.lock_watching().contains(key) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        self.watch_in_thread(key);
    }

    /// What the job under `key` has reported so far, or null.
    pub(super) fn tokens(&self, key: &str) -> Result<Answer, PortError> {
        let reported = self
            .live(key)
            .reported_tokens(&JobHandle(key.to_string()))?;
        Ok(Answer::Value(
            reported.map_or(serde_json::Value::Null, Into::into),
        ))
    }

    /// What the model job `key` left on record ([`SessionFacts`]).
    pub(super) fn session_facts(&self, key: &str, ended: bool) -> Result<Answer, PortError> {
        check_key(key)?;
        let live = self.live(key);
        let job = JobHandle(key.to_string());
        let facts = SessionFacts {
            can_resume: live.can_resume(&job),
            harness: live.harness_name(key),
            finished_at: live.finished_at(&job).map(|at| at.0),
            compactions: live.compactions_confirmed(&job, ended)?,
            supervisor_gone: live.supervisor_gone(key),
        };
        let value = serde_json::to_value(facts).map_err(|e| failed(e.to_string()))?;
        Ok(Answer::Value(value))
    }

    pub(super) fn hub_answers(&self, key: &str, within_ms: u64) -> Result<Answer, PortError> {
        let answers = self.live(key).hub_answers(
            &JobHandle(key.to_string()),
            Duration::from_millis(within_ms),
        )?;
        Ok(Answer::Value(answers.into()))
    }

    pub(super) fn stop_session(
        &self,
        key: &str,
        session: &str,
        within_ms: u64,
    ) -> Result<Answer, PortError> {
        let stopped = self.live(key).stop_session(
            &JobHandle(key.to_string()),
            session,
            Duration::from_millis(within_ms),
        )?;
        let stopped =
            serde_json::to_value(stopped).map_err(|e| failed(format!("session stop: {e}")))?;
        Ok(Answer::Value(stopped))
    }

    /// A job that ended, with the nonce and head of its order beside the
    /// fields of [`Ended`] when the review runner holds it: `yardd` writes a
    /// receipt from it for a job that ended while it was down.
    pub(crate) fn result(&self, key: &str) -> Result<Answer, PortError> {
        // A check whose shell ended but whose wait fails answers failed here
        // too, as `watch` sends it: yardd that missed the `ended` (down, or
        // the worker restarted) still gets the outcome (t-1032).
        let ended = match self.ended(key) {
            // As in `watch`, a remover that could not be built stays an
            // error.
            Err(error)
                if self.check_exited(key)
                    && !error.to_string().contains(&RemoverFailed.to_string()) =>
            {
                Some(self.failed_after_exit(key, &error))
            }
            other => other?,
        };
        let Some(ended) = ended else {
            return Ok(Answer::Value(serde_json::Value::Null));
        };
        let mut value = serde_json::to_value(ended).map_err(|e| failed(e.to_string()))?;
        if let (Some((nonce, head)), Some(fields)) =
            (self.review_answer(key), value.as_object_mut())
        {
            fields.insert("nonce".to_string(), nonce.into());
            fields.insert("head".to_string(), head.into());
        }
        Ok(Answer::Value(value))
    }
}
