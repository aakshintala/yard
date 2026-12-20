//! The helper runner (`docs/design/harness.md`, section 1): helper jobs an
//! activation starts, waits on and reads, and their ends recorded as the
//! activation is polled or ends. Re-exported from `activations`.
//!
//! Holds: starting, polling, recording, cancelling and waiting on helper
//! jobs, and what `yard job wait` says of one that ended.
//!
//! Edit it for: `yard job run`, `yard job wait` and how a helper job ends.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::config::Config;
use crate::ports::job_runner::{ActivationJob, JobHandle, JobKind, JobRunner, JobSpec, JobState};
use crate::store::{ActivationState, CANCELLED, Helper, Store, TicketKind};
use crate::types::{JobId, TicketId, Tier};

/// Start a helper job (`docs/design/harness.md`, section 1) for the
/// activation whose token `store` runs with: on `model`, with `prompt`, in
/// `cwd` or else the activation's own directory, until the activation's
/// limit. Refused, starting nothing, for a model no harness serves or one
/// whose harness does not carry the environment, since `YARD_DELEGATED`
/// is a helper's one safeguard.
pub fn run_helper(
    store: &Store,
    config: &Config,
    jobs: &dyn JobRunner,
    model: &str,
    prompt: &str,
    cwd: Option<&Path>,
) -> Result<Helper, String> {
    start_helper(store, config, Start::Here { jobs, cwd }, model, prompt)
}

/// Where a `yard job run --slot` helper is placed (`docs/design/harness.md`,
/// section 1): `repo` on `host`, a host that builds it, and how to make its
/// fresh worktree there and reach that host's job runner.
pub struct SlotPlace<'a> {
    pub repo: String,
    pub host: String,
    /// A fresh worktree of the repo's base branch on `host`, named by the
    /// ticket number [`slot_checkout`] gives, and the runner of `host`.
    #[allow(clippy::type_complexity)]
    pub ready: &'a dyn Fn(TicketId) -> Result<(PathBuf, Box<dyn JobRunner>), String>,
}

/// The ticket number a `--slot` helper's worktree is named by: no ticket's,
/// far above any a store gives, so it names the helper's checkout alone.
/// The job's key still names ticket 0, as every helper's does.
pub fn slot_checkout(helper: JobId) -> TicketId {
    TicketId(SLOT_CHECKOUTS + helper.0)
}

const SLOT_CHECKOUTS: i64 = 1_000_000_000_000;

/// [`run_helper`] for `yard job run --slot`: the job is placed on
/// `place.host`, runs in a fresh worktree of the repo's base branch there,
/// and holds a token that runs its own job's builds and nothing else
/// (`yard slot run`, with `YARD_JOB` set to its key). Its git refuses every
/// push. The worktree is removed once the job ended ([`sweep_slot_helpers`]).
pub fn run_slot_helper(
    store: &Store,
    config: &Config,
    place: &SlotPlace<'_>,
    model: &str,
    prompt: &str,
) -> Result<Helper, String> {
    start_helper(store, config, Start::Placed(place), model, prompt)
}

enum Start<'a> {
    Here {
        jobs: &'a dyn JobRunner,
        cwd: Option<&'a Path>,
    },
    Placed(&'a SlotPlace<'a>),
}

/// Remove the worktree of each `--slot` helper that ended, through
/// `remove(host, repo, ticket)`, and record it removed. One that fails is
/// tried again on the next call.
pub fn sweep_slot_helpers(
    store: &Store,
    remove: &dyn Fn(&str, &str, TicketId) -> Result<(), String>,
) -> Vec<String> {
    let mut failures = Vec::new();
    let ended = match store.slot_helpers_to_remove() {
        Ok(ended) => ended,
        Err(error) => return vec![error.to_string()],
    };
    for helper in ended {
        let removed = remove(&helper.host, &helper.repo, slot_checkout(helper.id)).and_then(|()| {
            store
                .slot_helper_removed(helper.id)
                .map_err(|error| error.to_string())
        });
        if let Err(error) = removed {
            failures.push(format!("helper job {}'s worktree: {error}", helper.id.0));
        }
    }
    failures
}

fn start_helper(
    store: &Store,
    config: &Config,
    start: Start<'_>,
    model: &str,
    prompt: &str,
) -> Result<Helper, String> {
    match config.harness_for(model) {
        None => return Err(format!("no [harness] serves model {model}")),
        Some((name, harness)) if !harness.carries_env => {
            return Err(format!(
                "model {model} runs in harness {name}, whose jobs do not get the caller's \
                 environment (carries_env = false): a helper job there would not carry \
                 YARD_DELEGATED, so it is refused. Pick a model another harness serves"
            ));
        }
        Some(_) => {}
    }
    if prompt.trim().is_empty() {
        return Err("the prompt is empty".to_string());
    }
    let helper = store.new_helper(model).map_err(|error| error.to_string())?;
    let row = store
        .activation(helper.parent)
        .map_err(|error| error.to_string())?;
    let role = config.role(&row.role);
    // What is left of the activation's own time, and at least a minute:
    // the engine stops the helper when the activation ends in any case.
    let limit_ms = role.activation_max_minutes as i64 * 60_000;
    let left = row
        .started_at
        .map_or(limit_ms, |started| started.0 + limit_ms - store.now().0);
    let timeout_ms = u64::try_from(left.max(60_000)).unwrap_or(60_000);
    let failed = |reason: String| -> String {
        let reason = format!("failed: it could not start: {reason}");
        match store.finish_helper(
            helper.id,
            JobState::Failed,
            "",
            (None, &Default::default()),
            Some(&reason),
        ) {
            Ok(_) => format!("helper job {} {reason}", helper.id.0),
            Err(error) => error.to_string(),
        }
    };
    let (worktree, token, placed) = match start {
        Start::Here { cwd, .. } => {
            let worktree = match cwd {
                Some(cwd) => cwd.to_path_buf(),
                None => role
                    .charter
                    .as_ref()
                    .and_then(|charter| charter.parent())
                    .map_or_else(|| config.jobs.state.clone(), Path::to_path_buf),
            };
            (worktree, None, None)
        }
        Start::Placed(place) => {
            // Placed first, so a worktree made and then not used is still
            // swept once the row ends.
            store
                .place_helper(helper.id, &place.repo, &place.host)
                .map_err(|error| failed(error.to_string()))?;
            let (worktree, jobs) = (place.ready)(slot_checkout(helper.id)).map_err(&failed)?;
            let token = crate::service::actor::generate(crate::service::actor::Kind::Helper)
                .map_err(|_| failed("no random bytes for its token".to_string()))?;
            let expires = crate::types::Timestamp(store.now().0 + timeout_ms as i64);
            store
                .issue_helper_token(
                    helper.parent,
                    &helper.key,
                    &crate::service::actor::hash(&token),
                    expires,
                )
                .map_err(|error| failed(error.to_string()))?;
            (
                worktree,
                Some(crate::ports::job_runner::LaneToken(token)),
                Some(jobs),
            )
        }
    };
    let jobs: &dyn JobRunner = match (&placed, &start) {
        (Some(placed), _) => &**placed,
        (None, Start::Here { jobs, .. }) => *jobs,
        (None, Start::Placed(_)) => unreachable!("a placed helper has its host's runner"),
    };
    let spec = JobSpec {
        models: None,
        command: None,
        quota: Default::default(),
        not_harness: Vec::new(),
        head: None,
        slot: None,
        builds: None,
        // No ticket: the key names ticket 0, as an activation's does.
        ticket: TicketId(0),
        ticket_kind: TicketKind::Task,
        kind: JobKind::Helper,
        worktree,
        brief: prompt.to_string(),
        revision: 0,
        findings: Vec::new(),
        authors: Vec::new(),
        builder: None,
        tier: Tier::Normal,
        repair: None,
        conflict: None,
        merge_review: None,
        docs: String::new(),
        // A `--slot` helper's token runs its own job's builds; any other
        // helper holds none.
        token,
        lane: Default::default(),
        token_limit: None,
        activation: Some(ActivationJob {
            id: helper.parent,
            model: model.to_string(),
            timeout_ms,
            // Nor the activation's.
            token: String::new(),
            // Nor does it compact: its environment carries no window.
            compact_window_tokens: 0,
            permission_wait_secs: None,
            // Nor does it ratify: no auto-mode rules.
            auto_mode_settings: None,
        }),
        build_only: false,
        failed_first: Vec::new(),
    };
    let handle = jobs
        .start(&helper.key, &spec)
        .map_err(|error| failed(error.to_string()))?;
    settle_started(store, jobs, &helper, &handle)
}

/// Record the handle of `helper`, whose job has just started, unless the
/// helper was ended while its start was on its way: the activation ended and
/// cancelled the row when the runner had no job to stop. Then the job is
/// stopped, so it does not outlive its parent.
pub(super) fn settle_started(
    store: &Store,
    jobs: &dyn JobRunner,
    helper: &Helper,
    handle: &JobHandle,
) -> Result<Helper, String> {
    store
        .set_job_handle(helper.id, &handle.0)
        .map_err(|error| error.to_string())?;
    let now = store.helper(helper.id).map_err(|error| error.to_string())?;
    let running = store
        .activation(now.parent)
        .map_err(|error| error.to_string())?
        .state
        == ActivationState::Running;
    if now.state.is_some() || !running {
        jobs.stop(&helper.key).map_err(|error| error.to_string())?;
        if now.state.is_none() {
            let reason = format!("{CANCELLED}activation A-{} ended", now.parent);
            store
                .finish_helper(
                    helper.id,
                    JobState::Failed,
                    "",
                    (None, &Default::default()),
                    Some(&reason),
                )
                .map_err(|error| error.to_string())?;
        }
        return Err(format!(
            "activation A-{} ended before helper job {} started: it was stopped",
            now.parent, helper.id.0
        ));
    }
    Ok(now)
}

/// Record the end of each of `activation`'s helper jobs that has ended.
pub(super) fn poll_helpers(
    store: &Store,
    jobs: &dyn JobRunner,
    activation: i64,
) -> Result<(), String> {
    for helper in store
        .helpers(activation, true)
        .map_err(|error| error.to_string())?
    {
        poll_helper(store, jobs, &helper, Duration::ZERO)?;
    }
    Ok(())
}

/// Wait up to `wait` for `helper` to end, and record its end when it did.
/// Returns the row as it stands.
fn poll_helper(
    store: &Store,
    jobs: &dyn JobRunner,
    helper: &Helper,
    wait: Duration,
) -> Result<Helper, String> {
    let handle = match &helper.handle {
        Some(handle) => JobHandle(handle.clone()),
        None => match jobs.find(&helper.key).map_err(|error| error.to_string())? {
            Some(handle) => handle,
            // Its start is still on its way, or was cut short: the service
            // went down between the row and the start. A row this old with
            // no job is a start that will never come.
            None => {
                let age = store.now().0 - helper.started_at.0;
                if age < HELPER_START_GRACE.as_millis() as i64 {
                    return Ok(helper.clone());
                }
                return store
                    .finish_helper(
                        helper.id,
                        JobState::Failed,
                        "",
                        (None, &Default::default()),
                        Some("failed: its start was interrupted, no job was ever started"),
                    )
                    .map_err(|error| error.to_string());
            }
        },
    };
    match jobs
        .wait_for(&handle, wait)
        .map_err(|error| error.to_string())?
    {
        Some(state) => record_helper(store, jobs, helper, &handle, state, None),
        None => Ok(helper.clone()),
    }
}

/// Record how `helper` ended: its text, its usage and, for a failure, the
/// reason, which is `cancelled` when given, else the last line of its text.
fn record_helper(
    store: &Store,
    jobs: &dyn JobRunner,
    helper: &Helper,
    handle: &JobHandle,
    state: JobState,
    cancelled: Option<&str>,
) -> Result<Helper, String> {
    let result = jobs.result(handle).map_err(|error| error.to_string())?;
    let reason = match (state, cancelled) {
        (_, Some(why)) => Some(format!("{CANCELLED}{why}")),
        (JobState::Succeeded, None) => None,
        (JobState::Failed, None) => Some(format!(
            "failed: {}",
            failure(&result.log, result.errors.as_deref())
        )),
    };
    store
        .finish_helper(
            helper.id,
            state,
            &result.log,
            (result.tokens, &result.usage),
            reason.as_deref(),
        )
        .map_err(|error| error.to_string())
}

/// Why a job whose text is at `log` failed: the last line of the harness's
/// own error output at `errors` (a limit or provider message lives there
/// alone), else the text's last line that is not its `STATUS:` line, cut to
/// 300 bytes.
fn failure(log: &str, errors: Option<&str>) -> String {
    let last = |path: &str| {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        text.lines()
            .rev()
            .map(str::trim)
            .find(|line| !line.is_empty() && !line.starts_with("STATUS:"))
            .map(|line| crate::brief::cut(line, 300))
    };
    errors
        .and_then(last)
        .or_else(|| last(log))
        .unwrap_or_else(|| "the job ended with no text saying why".to_string())
}

/// Stop each helper job of `activation` that is still running, as its
/// activation ends (`why`): one that ended first is recorded as it ended.
/// A helper whose usage cannot be read after the stop keeps none.
pub(super) fn cancel_helpers(
    store: &Store,
    jobs: &dyn JobRunner,
    activation: i64,
    why: &str,
) -> Result<(), String> {
    let why = format!("activation A-{activation} ended ({why})");
    for helper in store
        .helpers(activation, true)
        .map_err(|error| error.to_string())?
    {
        let helper = poll_helper(store, jobs, &helper, Duration::ZERO)?;
        if helper.state.is_some() {
            continue;
        }
        jobs.stop(&helper.key).map_err(|error| error.to_string())?;
        let handle = helper
            .handle
            .clone()
            .map(JobHandle)
            .or_else(|| jobs.find(&helper.key).ok().flatten());
        let read = handle.as_ref().and_then(|handle| {
            jobs.wait_for(handle, Duration::ZERO)
                .ok()
                .flatten()
                .map(|_| handle)
        });
        let recorded = match read {
            Some(handle) => {
                record_helper(store, jobs, &helper, handle, JobState::Failed, Some(&why))
            }
            None => Err("not ended".to_string()),
        };
        if recorded.is_err() {
            store
                .finish_helper(
                    helper.id,
                    JobState::Failed,
                    "",
                    (None, &Default::default()),
                    Some(&format!("{CANCELLED}{why}")),
                )
                .map_err(|error| error.to_string())?;
        }
    }
    Ok(())
}

/// Wait for helper job `id` of `role` to end, recording its end when this
/// is the first to see it. Stops early, with an error, when `gone` says the
/// waiter left.
pub fn wait_helper(
    store: &Store,
    jobs: &dyn JobRunner,
    id: JobId,
    role: &str,
    gone: &mut dyn FnMut() -> bool,
) -> Result<Helper, String> {
    let mut helper = store.helper(id).map_err(|error| error.to_string())?;
    if helper.role != role {
        return Err(format!(
            "helper job {} is {}'s, not {role}'s",
            id.0, helper.role
        ));
    }
    loop {
        if helper.state.is_some() {
            return Ok(helper);
        }
        let polled = poll_helper(store, jobs, &helper, HELPER_SLICE)?;
        if polled.state.is_some() {
            return Ok(polled);
        }
        if gone() {
            return Err(format!("stopped waiting for helper job {}", id.0));
        }
        // A start still on its way waits a slice; a runner that answers at
        // once is not asked again in a tight loop.
        std::thread::sleep(match polled.handle {
            None => HELPER_SLICE,
            Some(_) => HELPER_SLICE / 4,
        });
        helper = store.helper(id).map_err(|error| error.to_string())?;
    }
}

/// How long a helper row may have no job at the runner before its start is
/// taken as lost.
pub(super) const HELPER_START_GRACE: Duration = Duration::from_secs(120);

/// How long one step of a wait for a helper blocks on its runner.
const HELPER_SLICE: Duration = Duration::from_secs(1);

/// What `yard job wait` says of a helper that ended (D-223-1): done, its
/// final text on stdout and exit 0, with a note on stderr when it has
/// none; failed or cancelled, nothing on stdout, exit 1 and one line on
/// stderr with the state and the reason.
pub fn helper_output(helper: &Helper) -> Result<crate::cli::Output, String> {
    let value = serde_json::to_value(helper).map_err(|error| error.to_string())?;
    let output = |text: String, code: u8, note: Option<String>| crate::cli::Output {
        value: value.clone(),
        text,
        code,
        raw: true,
        notes: note.into_iter().collect(),
    };
    match helper.state {
        None => Err(format!("helper job {} has not ended", helper.id.0)),
        Some(JobState::Succeeded) => {
            let log = helper.log.as_deref().unwrap_or_default();
            let text = std::fs::read_to_string(log).map_err(|error| {
                format!(
                    "helper job {}'s text at {log} cannot be read: {error}",
                    helper.id.0
                )
            })?;
            match text.trim().is_empty() {
                true => Ok(output(
                    String::new(),
                    0,
                    Some("the helper ended with no text".to_string()),
                )),
                false => Ok(output(text, 0, None)),
            }
        }
        Some(JobState::Failed) => {
            let reason = helper
                .reason
                .clone()
                .unwrap_or_else(|| "failed: no reason was recorded".to_string());
            Ok(output(String::new(), 1, Some(reason)))
        }
    }
}
