//! The helper runner (`docs/design/harness.md`, section 1): helper jobs an
//! activation starts, waits on and reads, and their ends recorded as the
//! activation is polled or ends. The chief and an `owner` token run the
//! same jobs outside any activation (t-1211): those name their caller, run
//! until the normal job timeout, and are recorded by the tick as they end.
//! A kept helper (`--keep`, t-1446) is an activation's job that goes on when
//! the activation ends: it runs and is recorded as a caller's job is, and
//! its commitment starts the role again unless the role read or killed it.
//! Re-exported from `activations`.
//!
//! Holds: starting, polling, recording, cancelling and waiting on helper
//! jobs, and what `yard job wait` says of one that ended.
//!
//! Edit it for: `yard job run`, `yard job wait`, `yard job kill` and how a
//! helper job ends.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::config::Config;
use crate::ports::job_runner::{ActivationJob, JobHandle, JobKind, JobRunner, JobSpec, JobState};
use crate::service::actor::OWNER_IDENTITY;
use crate::store::{
    ActivationState, CANCELLED, CommitmentState, EndReason, Helper, Store, TicketKind,
};
use crate::types::{JobId, TicketId, Tier};

/// Start a helper job (`docs/design/harness.md`, section 1) for the
/// activation whose token `store` runs with: on `model`, with `prompt`, in
/// `cwd` or else the activation's own directory, until the activation's
/// limit. With `keep` it goes on when the activation ends, until the normal
/// job timeout, and its commitment is recorded with it. Refused, starting
/// nothing, for a model no harness serves or one whose harness does not
/// carry the environment, since `YARD_DELEGATED` is a helper's one safeguard.
pub(crate) fn run_helper(
    store: &Store,
    config: &Config,
    jobs: &dyn JobRunner,
    model: &str,
    prompt: &str,
    cwd: Option<&Path>,
    keep: bool,
) -> Result<Helper, String> {
    let start = Start::Here { jobs, cwd };
    start_helper(store, config, start, model, prompt, keep)
}

/// Whether `name` may run `yard job run` outside any activation (t-1211):
/// the chief, the role whose table says `chief = true` (and so
/// `activations = false`), or the `owner` identity. Any other role, a
/// non-activating one too, needs an activation.
pub(crate) fn may_run_as_caller(config: &Config, name: &str) -> bool {
    name == OWNER_IDENTITY
        || config
            .roles
            .as_ref()
            .and_then(|roles| roles.get(name))
            .is_some_and(|role| role.chief && !role.activations)
}

/// Start a job `caller` runs outside any activation (t-1211): the chief
/// (the role with `chief = true`) or `owner`. The same model and
/// safeguard rules as an activation's helper; its parent is the caller, it
/// runs until the normal job timeout (`[jobs] job_timeout_secs`, there
/// being no activation limit), in `cwd` or else the chief's charter
/// directory or yard's state directory. The chief's jobs count against its
/// `max_tokens_per_day` when one is set, and a chief at its cap is refused;
/// the owner's are uncapped, and both are counted.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_caller_helper(
    store: &Store,
    config: &Config,
    jobs: &dyn JobRunner,
    caller: &str,
    model: &str,
    prompt: &str,
    cwd: Option<&Path>,
) -> Result<Helper, String> {
    admit_caller(store, config, caller, model, prompt)?;
    let helper = store
        .new_caller_helper(caller, model)
        .map_err(|error| error.to_string())?;
    let worktree = match cwd {
        Some(cwd) => cwd.to_path_buf(),
        None => own_dir(config, caller),
    };
    launch(
        store,
        jobs,
        &helper,
        model,
        prompt,
        worktree,
        caller_timeout_ms(config),
    )
}

/// Refuse `yard job run --slot` to the owner token outside an activation:
/// of the callers, only the chief has it.
pub(crate) fn may_take_slot(caller: &str) -> Result<(), String> {
    match caller {
        OWNER_IDENTITY => Err(
            "--slot needs an activation or the chief's token: the owner \
             token runs helpers without it"
                .to_string(),
        ),
        _ => Ok(()),
    }
}

/// [`run_slot_helper`] for the chief outside any activation: a caller's job,
/// admitted as [`run_caller_helper`]'s is before any worktree is made, placed
/// and given a token as an activation's `--slot` helper is, bound to none.
pub(crate) fn run_caller_slot_helper(
    store: &Store,
    config: &Config,
    caller: &str,
    place: &SlotPlace<'_>,
    model: &str,
    prompt: &str,
) -> Result<Helper, String> {
    may_take_slot(caller)?;
    admit_caller(store, config, caller, model, prompt)?;
    let helper = store
        .new_caller_helper(caller, model)
        .map_err(|error| error.to_string())?;
    let start = Start::Placed(place);
    start_recorded(store, config, start, model, prompt, &helper)
}

/// A caller's job and a kept helper run until the normal job timeout
/// (`[jobs] job_timeout_secs`), there being no activation limit.
pub(super) fn caller_timeout_ms(config: &Config) -> u64 {
    u64::try_from(config.job_timeout().as_millis()).unwrap_or(u64::MAX)
}

/// Refuse a job `caller` may not run outside an activation: one not the
/// chief or `owner`, an unsafe model or empty prompt, or a chief at its
/// `max_tokens_per_day`.
pub(super) fn admit_caller(
    store: &Store,
    config: &Config,
    caller: &str,
    model: &str,
    prompt: &str,
) -> Result<(), String> {
    if !may_run_as_caller(config, caller) {
        return Err(format!(
            "yard job run runs only from an activation, the chief or an owner token: \
             {caller} is none of them"
        ));
    }
    refuse_unsafe(config, model, prompt)?;
    if caller != OWNER_IDENTITY
        && let Some(cap) = config.role(caller).max_tokens_per_day
    {
        let used = store
            .activation_tokens_today(caller)
            .map_err(|error| error.to_string())?;
        if used >= cap {
            return Err(format!(
                "{caller} has used {used} of its {cap} tokens today (max_tokens_per_day): \
                 it starts no job until the day turns"
            ));
        }
    }
    Ok(())
}

/// Where role `name`'s helper runs when it is given no folder: its charter
/// directory, else yard's state directory. Empty for a role with an account
/// of its own, whose runner then takes that account's folder.
fn own_dir(config: &Config, name: &str) -> std::path::PathBuf {
    let role = config.role(name);
    if role.account.is_some() {
        return std::path::PathBuf::new();
    }
    role.charter
        .as_ref()
        .and_then(|charter| charter.parent())
        .map_or_else(|| config.jobs.state.clone(), Path::to_path_buf)
}

/// Where a `yard job run --slot` helper is placed (`docs/design/harness.md`,
/// section 1): `repo` on `host`, a host that builds it, and how to make its
/// fresh worktree there and reach that host's job runner.
pub(crate) struct SlotPlace<'a> {
    /// Limits resolved by yardd for --output; none otherwise.
    pub(crate) outputs: Option<crate::ports::job_runner::live::OutputLimits>,
    pub(crate) repo: String,
    pub(crate) host: String,
    /// A fresh worktree of the repo's base branch on `host`, named by the
    /// ticket number [`slot_checkout`] gives, and the runner of `host`.
    #[allow(clippy::type_complexity)]
    pub(crate) ready: &'a dyn Fn(TicketId) -> Result<(PathBuf, Box<dyn JobRunner>), String>,
}

/// The ticket number a `--slot` helper's worktree is named by: no ticket's,
/// far above any a store gives, so it names the helper's checkout alone.
/// The job's key still names ticket 0, as every helper's does.
pub(crate) fn slot_checkout(helper: JobId) -> TicketId {
    TicketId(SLOT_CHECKOUTS + helper.0)
}

const SLOT_CHECKOUTS: i64 = 1_000_000_000_000;

/// [`run_helper`] for `yard job run --slot`: the job is placed on
/// `place.host`, runs in a fresh worktree of the repo's base branch there,
/// and holds a token that reads and runs its own job's builds
/// (`yard slot run`, with `YARD_JOB` set to its key), but cannot push.
/// The runner must not hold a push credential. The worktree is removed once
/// the job ended ([`sweep_slot_helpers`]).
pub(crate) fn run_slot_helper(
    store: &Store,
    config: &Config,
    place: &SlotPlace<'_>,
    model: &str,
    prompt: &str,
    keep: bool,
) -> Result<Helper, String> {
    start_helper(store, config, Start::Placed(place), model, prompt, keep)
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
pub(crate) fn sweep_slot_helpers(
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
    keep: bool,
) -> Result<Helper, String> {
    refuse_unsafe(config, model, prompt)?;
    if !keep {
        let helper = store.new_helper(model).map_err(|error| error.to_string())?;
        return start_recorded(store, config, start, model, prompt, &helper);
    }
    let role = store.activation_role().unwrap_or_default();
    let (helper, _) = store
        .new_kept_helper(model, config.role(role).max_parallel)
        .map_err(|error| error.to_string())?;
    let started = start_recorded(store, config, start, model, prompt, &helper);
    // The command says that it did not start, so nothing is owed on it.
    if started.is_err()
        && store
            .helper(helper.id)
            .is_ok_and(|helper| helper.state.is_some())
    {
        store
            .settle_kept(helper.id, CommitmentState::Dropped, "it did not start")
            .map_err(|error| error.to_string())?;
    }
    started
}

/// Start `helper`, whose row is written.
fn start_recorded(
    store: &Store,
    config: &Config,
    start: Start<'_>,
    model: &str,
    prompt: &str,
    helper: &Helper,
) -> Result<Helper, String> {
    // What is left of the activation's own time, and at least a minute: the
    // engine stops the helper when the activation ends in any case. A kept
    // helper and a caller's job have the normal job timeout.
    let timeout_ms = match helper.parent.filter(|_| !helper.keep) {
        None => caller_timeout_ms(config),
        Some(parent) => {
            let row = store
                .activation(parent)
                .map_err(|error| error.to_string())?;
            let limit_ms = config.role(&row.role).activation_max_minutes as i64 * 60_000;
            let left = row
                .started_at
                .map_or(limit_ms, |started| started.0 + limit_ms - store.now().0);
            u64::try_from(left.max(60_000)).unwrap_or(60_000)
        }
    };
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
        Start::Here { cwd, jobs, .. } => {
            let expires = crate::types::Timestamp(store.now().0 + timeout_ms as i64);
            let token = super::remote::helper_token(store, config, jobs, helper, expires)
                .map_err(failed)?;
            let worktree = match cwd {
                Some(cwd) => cwd.to_path_buf(),
                // On another machine, the folder of the account there.
                None if token.is_some() => PathBuf::new(),
                None => own_dir(config, &helper.role),
            };
            (worktree, token, None)
        }
        Start::Placed(place) => {
            // Placed first, so a worktree made and then not used is still
            // swept once the row ends.
            store
                .place_helper(helper.id, &place.repo, &place.host)
                .map_err(|error| failed(error.to_string()))?;
            let (worktree, jobs) = (place.ready)(slot_checkout(helper.id)).map_err(failed)?;
            let token = crate::service::actor::generate(crate::service::actor::Kind::Helper)
                .map_err(|_| failed("no random bytes for its token".to_string()))?;
            let expires = crate::types::Timestamp(store.now().0 + timeout_ms as i64);
            store
                .issue_helper_token(
                    helper.parent.filter(|_| !helper.keep),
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
    launch_with_token(
        store,
        jobs,
        helper,
        model,
        prompt,
        worktree,
        timeout_ms,
        token,
        match &start {
            Start::Placed(place) => place.outputs.clone(),
            _ => None,
        },
    )
}

fn refuse_unsafe(config: &Config, model: &str, prompt: &str) -> Result<(), String> {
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
    Ok(())
}

/// Ask the runner to start `helper`, recorded, and settle its handle.
pub(super) fn launch(
    store: &Store,
    jobs: &dyn JobRunner,
    helper: &Helper,
    model: &str,
    prompt: &str,
    worktree: std::path::PathBuf,
    timeout_ms: u64,
) -> Result<Helper, String> {
    launch_with_token(
        store, jobs, helper, model, prompt, worktree, timeout_ms, None, None,
    )
}

#[allow(clippy::too_many_arguments)]
fn launch_with_token(
    store: &Store,
    jobs: &dyn JobRunner,
    helper: &Helper,
    model: &str,
    prompt: &str,
    worktree: PathBuf,
    timeout_ms: u64,
    token: Option<crate::ports::job_runner::LaneToken>,
    outputs: Option<crate::ports::job_runner::live::OutputLimits>,
) -> Result<Helper, String> {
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
        edit: store
            .job_edit(helper.id)
            .map_err(|error| error.to_string())?
            .0
            .is_some(),
        worktree,
        brief: prompt.to_string(),
        revision: 0,
        findings: Vec::new(),
        authors: Vec::new(),
        family_preference: None,
        builder: None,
        tier: Tier::Normal,
        repair: None,
        check_log: None,
        conflict: None,
        merge_review: None,
        docs: String::new(),
        // A `--slot` helper's token runs its own job's builds; one on
        // another machine reaches `yardd` by its token; any other holds none.
        token,
        lane: Default::default(),
        token_limit: None,
        activation: Some(ActivationJob {
            warm_up: false,
            outputs,
            // A caller's job has no activation: id 0 sets no
            // `YARD_ACTIVATION` in its environment.
            id: helper.parent.unwrap_or(0),
            model: model.to_string(),
            timeout_ms,
            // No activation token is passed to a helper.
            token: String::new(),
            // Nor does it compact: its environment carries no window.
            compact_window_tokens: 0,
            // Nor does it cap its command output: its environment carries
            // no limit.
            command_output_max_chars: None,
            prompt_cache: None,
            // Nor does it ratify: no auto-mode rules.
            role_tools: None,
            auto_mode_settings: None,
            owner_messages: Vec::new(),
        }),
        build_only: false,
        failed_first: Vec::new(),
        compare_base: false,
    };
    let handle = match store.heed_remover(jobs.start(&helper.key, &spec)) {
        Ok(handle) => handle,
        Err(error) => {
            let reason = format!("failed: it could not start: {error}");
            store
                .finish_helper(
                    helper.id,
                    JobState::Failed,
                    "",
                    (None, &Default::default()),
                    Some(&reason),
                )
                .map_err(|error| error.to_string())?;
            return Err(format!("helper job {} {reason}", helper.id.0));
        }
    };
    settle_started(store, jobs, helper, &handle)
}

/// Record the handle of `helper`, whose job has just started, unless the
/// helper was ended while its start was on its way: the activation ended, or
/// its caller cancelled it, and the row was ended when the runner had no job
/// to stop. Then the job is stopped, so it does not outlive its parent. A
/// kept helper outlives it unless the parent was stopped.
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
    let Some(parent) = now.parent else {
        // A caller's job: only a cancel can have ended it while it started.
        if now.state.is_some() {
            jobs.stop(&helper.key).map_err(|error| error.to_string())?;
            return Err(format!(
                "helper job {} was cancelled before it started: it was stopped",
                helper.id.0
            ));
        }
        return Ok(now);
    };
    let row = store
        .activation(parent)
        .map_err(|error| error.to_string())?;
    let over = match now.keep {
        true => row.end_reason == Some(EndReason::Stopped),
        false => row.state != ActivationState::Running,
    };
    if now.state.is_some() || over {
        jobs.stop(&helper.key).map_err(|error| error.to_string())?;
        if now.state.is_none() {
            let reason = format!("{CANCELLED}activation A-{parent} ended");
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
            "activation A-{parent} ended before helper job {} started: it was stopped",
            helper.id.0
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
        if poll_helper(store, jobs, &helper, Duration::ZERO)?
            .state
            .is_none()
        {
            super::remote::reopen_helper(store, jobs, &helper);
        }
    }
    Ok(())
}

/// Record the end of each job a caller ran outside any activation, and of
/// each kept helper whose activation is over, that has ended: nobody need
/// wait for one for its usage to count.
pub(crate) fn poll_caller_helpers(store: &Store, jobs: &dyn JobRunner) -> Result<(), String> {
    for helper in store
        .running_caller_helpers()
        .map_err(|error| error.to_string())?
    {
        if poll_helper(store, jobs, &helper, Duration::ZERO)?
            .state
            .is_none()
        {
            super::remote::reopen_helper(store, jobs, &helper);
        }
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
                let mut reason =
                    "failed: its start was interrupted, no job was ever started".to_string();
                if let (Some(edit), _) = store
                    .job_edit(helper.id)
                    .map_err(|error| error.to_string())?
                    && edit.preparing
                {
                    reason.push_str(&format!(
                        "; its folder {}, if made, is left as it is",
                        edit.worktree
                    ));
                }
                return store
                    .finish_helper(
                        helper.id,
                        JobState::Failed,
                        "",
                        (None, &Default::default()),
                        Some(&reason),
                    )
                    .map_err(|error| error.to_string());
            }
        },
    };
    match store
        .heed_remover(jobs.wait_for(&handle, wait))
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
    let result = store
        .heed_remover(jobs.result(handle))
        .map_err(|error| error.to_string())?;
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
/// A helper whose usage cannot be read after the stop keeps none. A kept
/// helper is stopped only when the activation was `stopped`. A stop a move
/// asked for leaves slot and edit helpers, and fails until each other one is
/// confirmed ended.
pub(super) fn cancel_helpers(
    store: &Store,
    jobs: &dyn JobRunner,
    activation: i64,
    why: &str,
    stopped: bool,
) -> Result<(), String> {
    let why = format!("activation A-{activation} ended ({why})");
    let words = |error: crate::store::StoreError| error.to_string();
    let moved = store.stopped_by_move(activation).map_err(words)?;
    for helper in store
        .helpers(activation, true)
        .map_err(words)?
        .iter()
        .filter(|helper| stopped || !helper.keep)
    {
        if !moved {
            stop_helper(store, jobs, helper, &why)?;
        } else if !store.helper_placed(helper.id).map_err(words)? {
            stop_helper_confirmed(store, jobs, helper, &why)?;
        }
    }
    Ok(())
}

/// Cancel helper job `id` for `by`, who must be the one whose job it is
/// (its activation's role, or the caller that ran it) or `admin`
/// (D-1211-1, 2). One that already ended is returned as it ended. A kept
/// helper its own role cancels is done with and starts nothing, also when it
/// ended by itself first; one that admin cancelled still starts the role.
pub(crate) fn cancel_helper(
    store: &Store,
    jobs: &dyn JobRunner,
    id: JobId,
    by: &str,
    admin: bool,
) -> Result<Helper, String> {
    let helper = store.helper(id).map_err(|error| error.to_string())?;
    if !admin && helper.role != by {
        return Err(format!(
            "helper job {} is {}'s, not {by}'s: only its caller or admin cancels it",
            id.0, helper.role
        ));
    }
    let own = helper.keep && !admin;
    if own {
        store
            .hold_kept(id, STOP_HOLD_MS)
            .map_err(|error| error.to_string())?;
    }
    stop_helper(store, jobs, &helper, &format!("by {by}"))?;
    let helper = store.helper(id).map_err(|error| error.to_string())?;
    if own {
        store
            .settle_kept(id, CommitmentState::Done, "its role stopped it")
            .map_err(|error| error.to_string())?;
    }
    Ok(helper)
}

/// Stop `helper` if it still runs and record it cancelled (`why`); one that
/// ended first is recorded as it ended. A helper whose usage cannot be read
/// after the stop keeps none.
pub(super) fn stop_helper(
    store: &Store,
    jobs: &dyn JobRunner,
    helper: &Helper,
    why: &str,
) -> Result<(), String> {
    let helper = poll_helper(store, jobs, helper, Duration::ZERO)?;
    if helper.state.is_some() {
        return Ok(());
    }
    jobs.stop(&helper.key).map_err(|error| error.to_string())?;
    let handle = helper
        .handle
        .clone()
        .map(JobHandle)
        .or_else(|| jobs.find(&helper.key).ok().flatten());
    let read = handle.as_ref().and_then(|handle| {
        store
            .heed_remover(jobs.wait_for(handle, Duration::ZERO))
            .ok()
            .flatten()
            .map(|_| handle)
    });
    let recorded = match read {
        Some(handle) => record_helper(store, jobs, &helper, handle, JobState::Failed, Some(why)),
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
    Ok(())
}

/// [`stop_helper`] for a move: an error, with the helper still running, until
/// the runner confirms that its job ended.
pub(super) fn stop_helper_confirmed(
    store: &Store,
    jobs: &dyn JobRunner,
    helper: &Helper,
    why: &str,
) -> Result<(), String> {
    let helper = poll_helper(store, jobs, helper, Duration::ZERO)?;
    if helper.state.is_some() {
        return Ok(());
    }
    jobs.stop(&helper.key).map_err(|error| error.to_string())?;
    let handle = match &helper.handle {
        Some(handle) => Some(JobHandle(handle.clone())),
        None => jobs.find(&helper.key).map_err(|error| error.to_string())?,
    };
    if let Some(handle) = handle {
        let ended = store
            .heed_remover(jobs.wait_for(&handle, Duration::ZERO))
            .map_err(|error| error.to_string())?;
        if ended.is_none() {
            return Err(format!("helper job {} is not confirmed ended", helper.id.0));
        }
        let recorded = record_helper(store, jobs, &helper, &handle, JobState::Failed, Some(why));
        if recorded.is_ok() {
            return Ok(());
        }
    }
    store
        .finish_helper(
            helper.id,
            JobState::Failed,
            "",
            (None, &Default::default()),
            Some(&format!("{CANCELLED}{why}")),
        )
        .map_err(|error| error.to_string())?;
    Ok(())
}

/// Wait for helper job `id` of `role` (its activation's role, or the caller
/// that ran it) to end, recording its end when this is the first to see it.
/// `role` `None` is admin, who waits for any. Stops early, with an error,
/// when `gone` says the waiter left. For a kept helper's own role it holds
/// the wake, past the end too, until the answer is delivered and
/// [`helper_read`] closes the commitment; a reader that never gets the
/// answer lets the hold run out, and the end starts the role.
pub(crate) fn wait_helper(
    store: &Store,
    jobs: &dyn JobRunner,
    id: JobId,
    role: Option<&str>,
    gone: &mut dyn FnMut() -> bool,
) -> Result<Helper, String> {
    let mut helper = store.helper(id).map_err(|error| error.to_string())?;
    if let Some(role) = role
        && helper.role != role
    {
        return Err(format!(
            "helper job {} is {}'s, not {role}'s",
            id.0, helper.role
        ));
    }
    let own = helper.keep && role.is_some();
    loop {
        if own {
            store
                .hold_kept(id, WAIT_HOLD_MS)
                .map_err(|error| error.to_string())?;
        }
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

/// The role of helper `id` was given what `yard job wait` says of its end: a
/// kept one's commitment is done, so the end starts nothing. Called only once
/// the answer is written, so a result nobody got still starts the role.
/// Nothing for a helper that is not kept.
pub(crate) fn helper_read(store: &Store, id: JobId) -> Result<(), String> {
    store
        .settle_kept(id, CommitmentState::Done, crate::store::CLOSED_BY_READ)
        .map_err(|error| error.to_string())
}

/// How long a helper row may have no job at the runner before its start is
/// taken as lost.
pub(super) const HELPER_START_GRACE: Duration = Duration::from_secs(120);

/// How long a wait holds a kept helper's commitment at each step, and a kill
/// while it stops the job: longer than the step takes, and short enough that
/// the role is started soon when the reader dies.
const WAIT_HOLD_MS: i64 = 15_000;
const STOP_HOLD_MS: i64 = 60_000;

/// How long one step of a wait for a helper blocks on its runner.
const HELPER_SLICE: Duration = Duration::from_secs(1);

/// What `yard job wait` says of a helper that ended (D-223-1): done, its
/// final text on stdout and exit 0, with a note on stderr when it has
/// none; failed or cancelled, nothing on stdout, exit 1 and one line on
/// stderr with the state and the reason.
pub(crate) fn helper_output(helper: &Helper) -> Result<crate::cli::Output, String> {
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
