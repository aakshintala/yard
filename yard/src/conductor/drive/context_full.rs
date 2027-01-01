//! A code-writing job (build, fix, merge repair) whose context filled up: the
//! one retry with fixed reading limits, and what its park says
//! (`docs/design/pipeline.md`, "A context that fills up").

use super::*;

/// The retry rule for it. It is counted apart from the other rules: it spends
/// none of their retries, and none of theirs runs on top of it.
pub(super) const CONTEXT_FULL: &str = "context_full";

/// The error Claude Code ends such a job with, written to `stderr` alone.
const CONTEXT_FULL_ERROR: &str = "Autocompact is thrashing";

/// What the retry is told, in its brief and again after a compaction. It is
/// in no other brief (P-11529).
pub(super) const READING_LIMITS: &str = "\n\n## Read in smaller parts\n\n\
The last job on this step filled its context with what it read, and died. This is its one \
retry. Keep to these limits for the whole job:\n\n\
- Read at most 200 lines per call.\n\
- One file per call, and never several large reads at once.\n\
- Cap what every search, command and test prints at 6000 bytes, but let it finish and keep \
its exit status: `out=$(mktemp); <command> > \"$out\" 2>&1; code=$?; tail -c 6000 \"$out\"; \
echo \"exit $code, all output in $out\"; (exit $code)`. Never pipe it into `head`, which hides a \
failure and can stop the command early.\n\
- Write each part's code and tests to files before you read for the next part.\n\n\
The worktree is as that job left it. Look at `git status` and the diff first \
(`git diff HEAD --stat`, then one file at a time), and carry on from what is there. Throw \
away nothing uncommitted.\n";

/// Whether a job of `kind` writes code.
fn writes_code(kind: JobKind) -> bool {
    matches!(kind, JobKind::Build | JobKind::Fix)
}

/// Whether the harness's error output of `result` says the context filled up.
/// The job's text is not read: it is a model's words, which may quote it.
pub(super) fn context_filled(kind: JobKind, result: &JobResult) -> bool {
    writes_code(kind)
        && result
            .errors
            .as_ref()
            .and_then(|path| std::fs::read(path).ok())
            .is_some_and(|bytes| String::from_utf8_lossy(&bytes).contains(CONTEXT_FULL_ERROR))
}

/// The logs a failed job's park names: its text, or its error output in place
/// of an empty text; both when the context filled up beside some text.
pub(super) fn park_logs(kind: JobKind, result: &JobResult) -> Vec<String> {
    let has_content = |path: &str| std::fs::metadata(path).is_ok_and(|file| file.len() > 0);
    let full = context_filled(kind, result);
    match &result.errors {
        Some(errors) if has_content(errors) && !has_content(&result.log) => vec![errors.clone()],
        Some(errors) if full => vec![result.log.clone(), errors.clone()],
        _ => vec![result.log.clone()],
    }
}

impl Conductor<'_> {
    /// The job whose full context the `kind` job now due retries: `None` when
    /// no such retry stands. It stands until an unpark, or until a job of the
    /// kind does the step's work: a retry that is lost, or waits for a build
    /// slot, is still that one retry.
    #[inline(never)]
    pub(super) fn context_retry(
        &self,
        ticket: TicketId,
        kind: JobKind,
    ) -> Result<Option<JobId>, Halt> {
        if !writes_code(kind) {
            return Ok(None);
        }
        let events = self.events_named(ticket, &[UNPARKED, "job.retried"])?;
        let since = events
            .iter()
            .rposition(|event| matches!(event, Event::Unparked { .. }))
            .map_or(0, |at| at + 1);
        let retried = events[since..].iter().rev().find_map(|event| match event {
            Event::JobRetried {
                job, kind: k, rule, ..
            } if *k == kind && rule == CONTEXT_FULL => Some(*job),
            _ => None,
        });
        let Some(retried) = retried else {
            return Ok(None);
        };
        for job in self.store.jobs(ticket)? {
            if job.kind != kind || job.id <= retried {
                continue;
            }
            // A fix that ended on a flake or a red main did its work too.
            let answered = job.state == Some(JobState::Succeeded)
                || self.store.handoff(job.id)?.is_some_and(|handoff| {
                    matches!(
                        handoff.form["blocked"]["kind"].as_str(),
                        Some("flake" | "main_red")
                    )
                });
            if answered {
                return Ok(None);
            }
        }
        Ok(Some(retried))
    }

    /// What a park says of the failed `job` when the context filled up, in it
    /// or in the job it retried.
    #[inline(never)]
    pub(super) fn context_seen(
        &self,
        ticket: TicketId,
        kind: JobKind,
        job: JobId,
        result: &JobResult,
    ) -> Result<Option<String>, Halt> {
        let full = context_filled(kind, result);
        let cause = format!("filled its context (\"{CONTEXT_FULL_ERROR}\")");
        Ok(match self.context_retry(ticket, kind)? {
            Some(first) => Some(format!(
                "the {kind} job {cause} (job {}), was retried once with reading limits \
                 ({CONTEXT_FULL}), and the retry (job {}) {}",
                first.0,
                job.0,
                if full {
                    "filled it again"
                } else {
                    "failed too"
                }
            )),
            None => full.then(|| format!("the {kind} job {cause}")),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Claude Code's words for it.
    const RECORDED: &str = "Autocompact is thrashing: the context refilled to the limit within \
                            3 turns of the previous compact, 3 times in a row.";

    fn result(dir: &std::path::Path, text: &str, errors: &str) -> JobResult {
        let write = |name: &str, body: &str| {
            let path = dir.join(name);
            std::fs::write(&path, body).unwrap();
            path.display().to_string()
        };
        JobResult {
            log: write("text", text),
            errors: Some(write("stderr", errors)),
            tokens: None,
            usage: Default::default(),
            output: JobOutput::None,
            cut: false,
        }
    }

    #[test]
    fn the_recorded_error_is_recognised_in_a_code_writing_jobs_stderr() {
        let dir = crate::worker::tests::temp_dir("t1525");
        let full = result(&dir, "", RECORDED);
        assert!(context_filled(JobKind::Build, &full));
        assert!(context_filled(JobKind::Fix, &full));
        assert!(!context_filled(JobKind::Review, &full));
        assert_eq!(
            park_logs(JobKind::Build, &full),
            [full.errors.clone().unwrap()]
        );
        // A model's answer that quotes it is not the harness's error.
        let quoted = result(&dir, RECORDED, "");
        assert!(!context_filled(JobKind::Build, &quoted));
    }

    /// The capping command the limits give, run on a command that prints
    /// far over the cap and then fails: it runs to its end, its failure is
    /// the call's, and what is printed is bounded.
    #[test]
    fn the_output_cap_lets_a_command_finish_and_keeps_its_exit_status() {
        let dir = crate::worker::tests::temp_dir("t1525-cap");
        let from = READING_LIMITS.find("`out=").unwrap() + 1;
        let given = &READING_LIMITS[from..];
        let given = &given[..given.find('`').unwrap()];
        assert!(given.contains("<command>"), "{given}");
        let noisy = "sh -c 'head -c 300000 /dev/zero | tr \"\\0\" x; touch finished; \
                     echo LAST; exit 7'";
        let ran = crate::testing::command("sh")
            .args(["-c", &given.replace("<command>", noisy)])
            .current_dir(&dir)
            .env("TMPDIR", &*dir)
            .output()
            .unwrap();
        let printed = String::from_utf8(ran.stdout).unwrap();
        assert_eq!(ran.status.code(), Some(7), "{printed}");
        assert!(dir.join("finished").exists());
        assert!(printed.contains("LAST\nexit 7, "), "{printed}");
        assert!(printed.len() < 7000, "{}", printed.len());
    }

    #[test]
    fn an_empty_text_names_the_log_with_content() {
        let dir = crate::worker::tests::temp_dir("t1525-empty");
        let other = result(&dir, "", "API Error: 500");
        assert!(!context_filled(JobKind::Build, &other));
        assert_eq!(
            park_logs(JobKind::Build, &other),
            [other.errors.clone().unwrap()]
        );
        let said = result(&dir, "I failed.", "noise");
        assert_eq!(
            park_logs(JobKind::Build, &said),
            std::slice::from_ref(&said.log)
        );
    }
}
