//! Edit jobs (`docs/design/harness.md`, Edit mode; t-1211): a job the chief
//! or an `owner` token runs with `yard job run --edit`, in a fresh worktree
//! of a repo, and what yardd does once it ended: the gate, the push of
//! branch `job/<id>`, the worktree's removal. Re-exported from
//! `activations`.
//!
//! Holds: starting an edit job, finishing one, waiting for its finish and
//! what `yard job wait` says of it.
//!
//! Edit it for: how an edit job starts, its gate, its push and its removal.
//! The worktree and push themselves are the git port's (`Git::job_worktree`,
//! `Git::push_job`).

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use super::helpers::{admit_caller, caller_timeout_ms, launch};
use crate::config::Config;
use crate::ports::git::Git;
use crate::ports::job_runner::{JobRunner, JobState};
use crate::store::{EditJob, EditResult, GateResult, Helper, Store};
use crate::types::JobId;

/// What `yard job run --edit` asks: the repo, the base its branch starts
/// from (the repo's base branch when not given) and the gate run after.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EditAsk {
    pub(crate) repo: String,
    pub(crate) base: Option<String>,
    pub(crate) gate: Option<String>,
}

/// Start an edit job `caller` runs (the chief or `owner`; `yard job run
/// --edit`): the same admission as [`super::run_caller_helper`], then a
/// fresh worktree of `ask.repo` on a new branch `job/<id>` from its base,
/// made by `git` on the service host (its runner when worker-backed),
/// and the job in it until the normal job timeout. The job keeps every
/// helper rule (`YARD_DELEGATED`, no token), and its worktree holds no
/// credential: only the service host's protected Git pushes after it ended.
/// A repo the config does not name is refused; a worktree that cannot be
/// made ends the job failed.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_edit_helper(
    store: &Store,
    config: &Config,
    jobs: &dyn JobRunner,
    git: &dyn Git,
    caller: &str,
    model: &str,
    prompt: &str,
    ask: &EditAsk,
) -> Result<Helper, String> {
    admit_caller(store, config, caller, model, prompt)?;
    let Some(repo) = config.repos.get(&ask.repo) else {
        return Err(format!(
            "yard job run --edit: the config names no repo {}",
            ask.repo
        ));
    };
    let base = ask.base.clone().unwrap_or_else(|| repo.base_branch.clone());
    let helper = store
        .new_caller_helper(caller, model)
        .map_err(|error| error.to_string())?;
    // The edit and its folder's path are recorded before the folder is
    // made, so a start cut short leaves no folder that nothing names.
    let mut edit = EditJob {
        repo: ask.repo.clone(),
        base,
        gate: ask.gate.clone().filter(|gate| !gate.trim().is_empty()),
        worktree: String::new(),
        preparing: true,
    };
    let made = git
        .job_worktree_path(&ask.repo, helper.id.0)
        .map_err(|error| error.to_string())
        .and_then(|path| {
            edit.worktree = path.display().to_string();
            store
                .set_job_edit(helper.id, &edit)
                .map_err(|error| error.to_string())?;
            git.job_worktree(&ask.repo, helper.id.0, &edit.base)
                .map_err(|error| error.to_string())
        });
    let worktree = match made {
        Ok(worktree) => worktree,
        Err(error) => {
            let reason = format!("failed: its worktree could not be made: {error}");
            store
                .finish_helper(
                    helper.id,
                    JobState::Failed,
                    "",
                    (None, &Default::default()),
                    Some(&reason),
                )
                .map_err(|error| error.to_string())?;
            // A recorded edit gets its result now: `yard job wait` waits for
            // one, and the claim leaves a preparing edit for hours.
            if !edit.worktree.is_empty() {
                let result = EditResult {
                    diff_stat: "not read".to_string(),
                    error: Some(format!(
                        "the job never started; its folder {}, if made, is left as it is",
                        edit.worktree
                    )),
                    ..Default::default()
                };
                store
                    .finish_edit(helper.id, &result)
                    .map_err(|error| error.to_string())?;
            }
            return Err(format!("helper job {} {reason}", helper.id.0));
        }
    };
    edit.preparing = false;
    store
        .set_job_edit(helper.id, &edit)
        .map_err(|error| error.to_string())?;
    // A job that cannot start is ended failed; its edit is still finished,
    // so the worktree goes.
    launch(
        store,
        jobs,
        &helper,
        model,
        prompt,
        worktree.path,
        caller_timeout_ms(config),
    )
}

/// What yardd does once edit job `id` ended: run its gate in the worktree,
/// unless the job was cancelled; push what it left to `job/<id>` (never
/// forced, never main; nothing when it changed nothing); remove the
/// worktree, keeping the branch; record the result. A step that fails is
/// in the result's `error`, and the steps after it still run.
pub(crate) fn finish_edit(
    store: &Store,
    config: &Config,
    git: &dyn Git,
    id: JobId,
    edit: &EditJob,
) -> Result<EditResult, String> {
    let helper = store.helper(id).map_err(|error| error.to_string())?;
    let mut result = EditResult::default();
    // No job ever ran in this folder, and what is in it is not known: it is
    // named, and nothing is run, pushed or removed.
    if edit.preparing {
        result.diff_stat = "not read".to_string();
        result.error = Some(format!(
            "the job never started; its folder {}, if made, is left as it is",
            edit.worktree
        ));
        store
            .finish_edit(id, &result)
            .map_err(|error| error.to_string())?;
        return Ok(result);
    }
    let mut errors = Vec::new();
    let worktree = Path::new(&edit.worktree);
    if let Some(gate) = &edit.gate
        && !helper.cancelled()
    {
        result.gate = Some(if config.remote(&config.service.host) {
            git.run_job_gate(&edit.repo, id.0, gate, config.job_timeout())
                .unwrap_or_else(|error| GateResult {
                    passed: false,
                    tail: error.to_string(),
                })
        } else {
            run_gate(&config.jobs.path, worktree, gate, config.job_timeout())
        });
    }
    let message = format!("job {}: {}'s edit job", id.0, helper.role);
    let mut pushed_ok = false;
    match git.push_job(&edit.repo, id.0, &edit.base, &message) {
        Ok(pushed) => {
            pushed_ok = true;
            result.branch = pushed.branch;
            result.head = pushed.head.map(|head| head.0);
            result.diff_stat = pushed.diff_stat;
        }
        Err(error) => errors.push(format!(
            "the push failed: {error}; the worktree {} is kept, so the edits are not lost",
            edit.worktree
        )),
    }
    if !errors.is_empty() {
        result.error = Some(errors.join("; "));
    }
    result.unremoved = pushed_ok;
    // The result is recorded before the worktree goes: a restart between
    // the two finds the result, not a missing worktree. A failed push keeps
    // the worktree, so what the job left can be pushed by hand.
    store
        .finish_edit(id, &result)
        .map_err(|error| error.to_string())?;
    if pushed_ok {
        remove_edit_worktree(store, git, id, edit);
        // What the waiter reads is what the store holds now.
        if let (_, Some(now)) = store.job_edit(id).map_err(|error| error.to_string())? {
            return Ok(now);
        }
    }
    Ok(result)
}

/// Remove edit job `id`'s worktree, keeping its branch, and record that it
/// is gone. A removal that fails is recorded in the result's `error` and
/// tried again when yardd next claims the job
/// ([`Store::claim_unremoved_edits`]), as is one a restart cut short.
pub(crate) fn remove_edit_worktree(store: &Store, git: &dyn Git, id: JobId, edit: &EditJob) {
    let failure = match git.remove_job_worktree(&edit.repo, id.0) {
        Ok(()) => None,
        Err(error) => {
            eprintln!(
                "yardd: edit job {}: the worktree was not removed: {error}",
                id.0
            );
            Some(error.to_string())
        }
    };
    if let Err(error) = store.set_edit_removal(id, failure.as_deref()) {
        eprintln!("yardd: edit job {}: recording its removal: {error}", id.0);
    }
}

/// How much of the gate's output the result keeps: its last lines, at most
/// this many bytes.
const GATE_TAIL_BYTES: u64 = 4000;

/// How many of the gate's last lines the result keeps.
const GATE_TAIL_LINES: usize = 40;

/// Run `gate` with `sh -c` in `dir`, for at most `timeout`. Its environment
/// is cleared to `[jobs] path`, `HOME`, `TMPDIR` and `YARD_DELEGATED=1`:
/// the code it builds is the job's, and gets none of yardd's settings or
/// credentials. Passed when it exits 0 in time.
pub(crate) fn run_gate(path: &str, dir: &Path, gate: &str, timeout: Duration) -> GateResult {
    if !dir.is_dir() {
        return GateResult {
            passed: false,
            tail: "the worktree is gone, so the gate did not run".to_string(),
        };
    }
    match gate_output(path, dir, gate, timeout) {
        Ok((passed, tail)) => GateResult { passed, tail },
        Err(error) => GateResult {
            passed: false,
            tail: error,
        },
    }
}

fn gate_output(
    path: &str,
    dir: &Path,
    gate: &str,
    timeout: Duration,
) -> Result<(bool, String), String> {
    use std::os::unix::process::CommandExt;
    let file = tempfile_in(&std::env::temp_dir())?;
    let out = file
        .try_clone()
        .map_err(|error| format!("the gate's output file: {error}"))?;
    let err = file
        .try_clone()
        .map_err(|error| format!("the gate's output file: {error}"))?;
    let mut command = Command::new("sh");
    command
        .arg("-c")
        .arg(gate)
        .current_dir(dir)
        .env_clear()
        .env("PATH", path)
        .env("YARD_DELEGATED", "1")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(out)
        .stderr(err)
        .process_group(0);
    for name in ["HOME", "TMPDIR"] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    let mut child = command
        .spawn()
        .map_err(|error| format!("the gate could not start: {error}"))?;
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if Instant::now() >= deadline => {
                // The whole group: a build the gate started goes with it.
                let group = -(child.id() as i32);
                // SAFETY: kill(2) with a negative pid signals that process
                // group; it touches no memory.
                unsafe {
                    libc::kill(group, libc::SIGKILL);
                }
                let _ = child.wait();
                break None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(250)),
            Err(error) => return Err(format!("waiting for the gate: {error}")),
        }
    };
    let mut tail = read_tail(file)?;
    match status {
        Some(status) => Ok((status.success(), tail)),
        None => {
            tail.push_str(&format!(
                "\nthe gate was stopped after {}s (job_timeout_secs)",
                timeout.as_secs()
            ));
            Ok((false, tail))
        }
    }
}

/// A new unlinked file in `dir` for the gate's output.
fn tempfile_in(dir: &Path) -> Result<std::fs::File, String> {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    let path = dir.join(format!("yard-gate-{}-{nanos}", std::process::id()));
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|error| format!("the gate's output file {}: {error}", path.display()))?;
    let _ = std::fs::remove_file(&path);
    Ok(file)
}

/// The last [`GATE_TAIL_LINES`] lines of `file`, from at most its last
/// [`GATE_TAIL_BYTES`].
fn read_tail(mut file: std::fs::File) -> Result<String, String> {
    let error = |error: std::io::Error| format!("the gate's output: {error}");
    let length = file.seek(SeekFrom::End(0)).map_err(error)?;
    file.seek(SeekFrom::Start(length.saturating_sub(GATE_TAIL_BYTES)))
        .map_err(error)?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(error)?;
    let text = String::from_utf8_lossy(&bytes);
    let lines: Vec<&str> = text.trim_end().lines().collect();
    let start = lines.len().saturating_sub(GATE_TAIL_LINES);
    Ok(lines[start..].join("\n"))
}

/// Wait for yardd to finish edit job `id` after it ended (the gate, the
/// push), and return what it did. Stops early, with an error, when `gone`
/// says the waiter left.
pub(crate) fn wait_edit(
    store: &Store,
    id: JobId,
    gone: &mut dyn FnMut() -> bool,
) -> Result<EditResult, String> {
    loop {
        if let (_, Some(result)) = store.job_edit(id).map_err(|error| error.to_string())? {
            return Ok(result);
        }
        if gone() {
            return Err(format!(
                "stopped waiting for edit job {}'s gate and push",
                id.0
            ));
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

/// What `yard job wait` says of an edit job yardd finished: what the
/// helper's own end says ([`super::helper_output`]), then the branch, the
/// diff stat and the gate. Exit 1 when the job failed, the gate failed or a
/// step went wrong.
pub(crate) fn edit_output(
    helper: &Helper,
    result: &EditResult,
) -> Result<crate::cli::Output, String> {
    let mut output = super::helper_output(helper)?;
    let mut lines = Vec::new();
    match &result.branch {
        Some(branch) => lines.push(format!(
            "branch: {branch}{}",
            result
                .head
                .as_deref()
                .map_or(String::new(), |head| format!(" at {head}"))
        )),
        None => lines.push("branch: none pushed".to_string()),
    }
    lines.push(format!("diff: {}", result.diff_stat));
    if let Some(gate) = &result.gate {
        lines.push(format!(
            "gate: {}",
            if gate.passed { "passed" } else { "failed" }
        ));
        if !gate.tail.is_empty() {
            lines.push(gate.tail.clone());
        }
    }
    if let Some(error) = &result.error {
        lines.push(format!("error: {error}"));
    }
    let report = lines.join("\n");
    output.text = match output.text.trim_end().is_empty() {
        true => format!("{report}\n"),
        false => format!("{}\n\n{report}\n", output.text.trim_end()),
    };
    if result.gate.as_ref().is_some_and(|gate| !gate.passed) || result.error.is_some() {
        output.code = 1;
    }
    if let serde_json::Value::Object(map) = &mut output.value {
        map.insert(
            "edit".to_string(),
            serde_json::to_value(result).map_err(|error| error.to_string())?,
        );
    }
    Ok(output)
}
