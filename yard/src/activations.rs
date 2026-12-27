//! `yardd`'s activation engine (`docs/design/roles.md`, sections 3 and 5;
//! ticket R5). On each tick it ends the running activations whose job
//! ended, was asked to stop or ran past `activation_max_minutes`, then
//! starts the queued ones the store says may start: it builds each brief,
//! records it, and starts the job as kind `activation` on `[service] host`.
//! What starts and how one ended are the store's rules
//! ([`Store::startable_activations`], [`Store::end_activation`]).
//!
//! Holds: Activations started by the dispatcher's tick as job kind
//! `activation`, ended with a reason read from the store.
//!
//! Edit it for: `yard activation start`, `stop` (`docs/design/roles.md`,
//! sections 3, 5, 6, 7 and 8).

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::brief::Owners;
use crate::config::{Config, Model, Role};
use crate::ports::job_runner::{ActivationJob, JobHandle, JobKind, JobRunner, JobSpec, JobState};
use crate::service::actor::Kind;
use crate::session_age::Verdict;
use crate::store::{
    Activation, ActivationState, EndReason, Ended, Exit, Started, Store, StoreError, Subject,
    SubjectKind, TicketKind, Wake,
};
use crate::types::{TicketId, Tier};

pub(crate) mod edit;
mod helpers;
mod start_failure;
mod wake_model;
mod warm;
#[cfg(test)]
pub(crate) use warm::deny_every_tool;

pub use edit::{
    EditAsk, edit_output, finish_edit, remove_edit_worktree, run_edit_helper, wait_edit,
};
#[cfg(test)]
use helpers::{HELPER_START_GRACE, settle_started};
pub use helpers::{
    SlotPlace, cancel_helper, helper_output, helper_read, may_run_as_caller, poll_caller_helpers,
    run_caller_helper, run_helper, run_slot_helper, slot_checkout, sweep_slot_helpers, wait_helper,
};
use helpers::{cancel_helpers, poll_helpers};

/// One pass: queue the self-improvement runs and status notes that are due, end what
/// ended, then start what may start. Returns the ids
/// started. A row that cannot be ended or started is logged and left for
/// the next tick; a start that fails before its job could launch ends the
/// row `failed`, and one that fails after leaves it to be recovered by key.
pub fn tick(store: &Store, config: &Config, jobs: &dyn JobRunner) -> Result<Vec<i64>, StoreError> {
    store.set_activation_host(&config.service.host)?;
    // Each role's self-improvement run, when one is due (section 4).
    store.queue_due_improve()?;
    // A note whose preparation run ended without it, then each repo's status
    // note, or the run before it, when one is due (section 3).
    store.queue_missed_status_notes()?;
    store.queue_due_status(config.status.every_hours)?;
    // The stand-up: opened when its runs have ended, then its chair.
    store.standup_tick()?;
    for row in store.running_activations()? {
        // A helper that ended is recorded whether or not anyone waits on
        // it: its usage counts against the role's day.
        if let Err(error) = poll_helpers(store, jobs, row.id) {
            eprintln!("yardd: helper jobs of activation A-{}: {error}", row.id);
        }
        if let Err(error) = end_if_over(store, config, jobs, &row) {
            eprintln!("yardd: ending activation A-{}: {error}", row.id);
        }
    }
    // The chief's and the owner token's helpers, and kept helpers whose
    // activation has ended, which no activation polls: recorded as they end,
    // so they count in the caller's figures.
    if let Err(error) = poll_caller_helpers(store, jobs) {
        eprintln!("yardd: helper jobs with no running activation: {error}");
    }
    // A kept helper that ended while its role was reading it, when the
    // reader is gone and its hold has run out.
    if let Err(error) = store.wake_ended_kept() {
        eprintln!("yardd: commitments on kept helper jobs: {error}");
    }
    // Ended batches release unanswered members before this boundary's sweep.
    store.sweep_roles()?;
    let mut started = Vec::new();
    for row in store.startable_activations()? {
        // A previous launch in this same batch may have tripped the hold.
        if store.activations_held()? {
            break;
        }
        match start(store, config, jobs, &row) {
            Ok(true) => started.push(row.id),
            Ok(false) => {}
            Err(error) => {
                eprintln!("yardd: starting activation A-{}: {error}", row.id);
                if let Err(error) = start_failure::record(config, row.id, &error) {
                    eprintln!("yardd: recording startup error of A-{}: {error}", row.id);
                }
                // Marked running, the job may have launched though the reply
                // was lost: the row stays running, and a later tick finds the
                // job by its key, or stops the key before it ends the row
                // (contracts.md, rule 11). Before that nothing launched.
                if store.activation(row.id)?.state == ActivationState::Queued {
                    let failed = Exit::Job { succeeded: false };
                    store.end_activation(row.id, failed, &start_failure::ended(config, row.id))?;
                }
            }
        }
    }
    // After the starts, so a session started now counts as the cache's use.
    warm::pass(store, config, jobs);
    Ok(started)
}

/// End `row` when it was asked to stop, its job ended, or it ran out of
/// time; while it runs, keep the token total its job has reported so far.
/// A job that ended is read as it ended whatever the clock says, so a
/// restart of `yardd` after the limit does not turn a finished job into a
/// timeout. A job whose result cannot be read stays running: the next tick
/// reads it again, and unknown usage is only what a record that was read
/// does not give.
fn end_if_over(
    store: &Store,
    config: &Config,
    jobs: &dyn JobRunner,
    row: &Activation,
) -> Result<(), String> {
    let key = row.job_key();
    let max_ms = config.role(&row.role).activation_max_minutes as i64 * 60_000;
    let over = row
        .started_at
        .is_some_and(|started| store.now().0 - started.0 >= max_ms);
    let stop = row.stop_requested_at.is_some();
    let handle = handle(jobs, row)?;
    let state = match (&handle, stop) {
        (Some(handle), false) => jobs
            .wait_for(handle, Duration::ZERO)
            .map_err(|error| error.to_string())?,
        _ => None,
    };
    let mut ended = None;
    let exit = match (stop, state, &handle) {
        (true, _, _) => Exit::Stopped,
        // A job the supervisor cancelled at its limit while yardd was down
        // ended `failed`, but the limit is what ended it.
        // A job cut off with no exit recorded, of an activation started
        // before this run of yardd: the restart ended it, not the role
        // (D-1114-1, 2). One cut while yardd stays up is a real failure.
        (false, Some(JobState::Failed), Some(handle)) => {
            let (read, cut) = read_cut(jobs, handle)?;
            let timed_out = read.0.log.as_deref().is_some_and(log_timed_out);
            ended = Some(read);
            match timed_out {
                true => Exit::Timeout,
                false if cut && found_at_start(store, row)? => Exit::Interrupted,
                false => Exit::Job { succeeded: false },
            }
        }
        (false, Some(state), _) => Exit::Job {
            succeeded: state == JobState::Succeeded,
        },
        (false, None, _) if over => Exit::Timeout,
        // Marked running but never started: the start crashed.
        (false, None, None) => Exit::Job { succeeded: false },
        (false, None, Some(handle)) => {
            // Alive after this start: a loss later is not the start's.
            store.note_seen_running(row.id);
            match jobs.reported_tokens(handle) {
                Ok(Some(tokens)) => store
                    .record_running_tokens(row.id, tokens)
                    .map_err(|error| error.to_string())?,
                Ok(None) => {}
                Err(error) => eprintln!("yardd: usage of activation A-{}: {error}", row.id),
            }
            // A compaction a later turn followed that `restore` did not
            // record: the session works on without its state, so it stops
            // now and not at its end (section 10).
            let seen = jobs
                .compactions_confirmed(handle, false)
                .unwrap_or_else(|error| {
                    eprintln!("yardd: compactions of activation A-{}: {error}", row.id);
                    None
                });
            if !unrestored(store, row.id, seen)? {
                return Ok(());
            }
            Exit::Compacted
        }
    };
    // A start that crashed has no job to find: stop its key, so a launch
    // still on its way starts nothing, before the row ends.
    if matches!(exit, Exit::Stopped | Exit::Timeout | Exit::Compacted) || handle.is_none() {
        jobs.stop(&key).map_err(|error| error.to_string())?;
    }
    let (ended, seen) = match (ended, &handle) {
        (Some(ended), _) => ended,
        (None, Some(handle)) => read(jobs, handle)?,
        (None, None) => (start_failure::ended(config, row.id), None),
    };
    // A compaction that `restore` did not record, whatever else ended the
    // activation: the session ran on without its state put back. A `stopped`
    // one stays so: the owner's stop restarts nothing, and a stopped session
    // is never resumed (section 3, 10).
    let exit = match exit {
        Exit::Job { .. } | Exit::Timeout if unrestored(store, row.id, seen)? => Exit::Compacted,
        exit => exit,
    };
    // Its helper jobs end with it (harness.md section 1), but for kept ones
    // unless it was stopped, before its row does, so its delegated sums are whole when it ends.
    let why = match exit {
        Exit::Stopped => "stopped",
        Exit::Timeout => "timeout",
        Exit::Job { .. } => "its session exited",
        Exit::Compacted => "compacted",
        Exit::Interrupted => "a restart of yardd cut it off",
    };
    cancel_helpers(store, jobs, row.id, why, matches!(exit, Exit::Stopped))?;
    store
        .end_activation(row.id, exit, &ended)
        .map_err(|error| error.to_string())?;
    Ok(())
}

/// Whether the job showed more compactions than `restore` recorded for
/// activation `id`.
fn unrestored(store: &Store, id: i64, seen: Option<u32>) -> Result<bool, String> {
    let recorded = store
        .compactions_recorded(id)
        .map_err(|error| error.to_string())?;
    Ok(seen.is_some_and(|seen| u64::from(seen) > recorded))
}

/// Whether the job log at `path` ends with the note of a job cancelled at
/// its timeout.
fn log_timed_out(path: &str) -> bool {
    std::fs::read_to_string(path)
        .is_ok_and(|log| crate::ports::job_runner::supervise::ends_timed_out(&log))
}

fn handle(jobs: &dyn JobRunner, row: &Activation) -> Result<Option<JobHandle>, String> {
    match &row.handle {
        Some(handle) => Ok(Some(JobHandle(handle.clone()))),
        None => jobs.find(&row.job_key()).map_err(|error| error.to_string()),
    }
}

/// What the job reported: its log, its total and its usage; and the
/// compactions its session showed, from the harness's own transcript or
/// stream, else from the count in its record.
fn read(jobs: &dyn JobRunner, handle: &JobHandle) -> Result<(Ended, Option<u32>), String> {
    read_cut(jobs, handle).map(|(read, _)| read)
}

/// Whether `row` started before the newest run of `yardd` did and this run
/// never saw it running: that run found it cut off when it started (D-1114-1, 2).
fn found_at_start(store: &Store, row: &Activation) -> Result<bool, String> {
    // One this run saw alive survived the start: its loss is a fault.
    if store.was_seen_running(row.id) {
        return Ok(false);
    }
    let run = store.yardd_run_now().map_err(|error| error.to_string())?;
    Ok(match (run, row.started_at) {
        (Some(run), Some(started)) => started.0 < run.started_at.0,
        _ => false,
    })
}

/// [`read`], and whether the job was cut short with no end recorded.
fn read_cut(
    jobs: &dyn JobRunner,
    handle: &JobHandle,
) -> Result<((Ended, Option<u32>), bool), String> {
    let result = jobs.result(handle).map_err(|error| error.to_string())?;
    let seen = match jobs.compactions_confirmed(handle, true) {
        Ok(Some(seen)) => Some(seen),
        Ok(None) => result.usage.compactions,
        Err(error) => {
            eprintln!("yardd: compactions of {}: {error}", handle.0);
            result.usage.compactions
        }
    };
    let ended = Ended {
        startup_error: result
            .errors
            .as_deref()
            .or_else(|| {
                (Path::new(&result.log)
                    .file_name()
                    .is_some_and(|name| name == "stderr"))
                .then_some(result.log.as_str())
            })
            .and_then(start_failure::last_line),
        log: Some(result.log),
        tokens: result.tokens,
        tokens_in: result.usage.input_tokens,
        tokens_out: result.usage.output_tokens,
        cache_read: result.usage.cache_read_tokens,
        cache_write: result.usage.cache_write_tokens,
        wall_ms: result.usage.duration_ms,
        cost_usd: result.usage.cost_usd,
        cost_per_session: result.usage.cost_per_session,
        last_context: result.usage.last_context,
        owner_unread: result.usage.owner_unread,
        failure: result.usage.failure,
        repeated_error_at: result.usage.repeated_error_at,
    };
    Ok(((ended, seen), result.cut))
}

/// The brief `name` gets for `subject` from the store as it is now, with
/// `owners` given as messages of their own and `read_at` the `shown_seq` its
/// prompt will record. `turn` is whether it is for a stand-up's run.
#[allow(clippy::too_many_arguments)] // what one brief is built from, each named at the call
pub(crate) fn brief_of(
    store: &Store,
    config: &Config,
    name: &str,
    charter_path: &Path,
    subject: Subject,
    carried: Option<i64>,
    owners: Owners,
    read_at: i64,
    turn: bool,
) -> Result<crate::brief::Brief, String> {
    let role = config.role(name);
    let read = |path: &Path| {
        std::fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))
    };
    let charter = read(charter_path)?;
    // Read each brief, so an owner's edit is in the next one.
    let authority = config.authority.read()?;
    // Every run reads the names, its own brief or not (roles.md section 6).
    let owned = crate::brief::role_names(store, config).map_err(|error| error.to_string())?;
    let names: Vec<(&str, &str)> = owned
        .iter()
        .map(|(id, name)| (id.as_str(), name.as_str()))
        .collect();
    match subject.kind {
        // The self-improvement run has its own brief (section 4).
        SubjectKind::Improve => {
            let preamble = crate::briefs::with_role_names(
                &config.jobs.briefs,
                &names,
                &crate::briefs::improve_preamble(&config.jobs.briefs)?,
            )?;
            crate::improve::build(store, name, &role, &preamble, &authority, &charter)
        }
        // The status note has its own brief, ending on the facts pack.
        SubjectKind::Status => crate::status_note::build(
            store,
            &config.jobs.briefs,
            &role,
            subject.id.unwrap_or_default(),
            &names,
            &authority,
            &charter,
        ),
        _ => {
            let preamble = crate::briefs::activation_preamble(&config.jobs.briefs, &names)?;
            let triage = crate::brief::triage_for(store, config, name, subject)?;
            crate::brief::build_carrying(
                store, name, &role, subject, &preamble, &authority, &charter, &triage, carried,
                owners, read_at, turn,
            )
            .map_err(|error| error.to_string())
        }
    }
}

/// [`brief_of`] for `row`'s activation: a stand-up activation ends on the
/// stand-up's text and ask (section 4), at a start and after a compaction.
#[allow(clippy::too_many_arguments)] // `brief_of`'s, with the row
fn activation_brief(
    store: &Store,
    config: &Config,
    row: &Activation,
    charter_path: &Path,
    subject: Subject,
    carried: Option<i64>,
    owners: Owners,
    read_at: i64,
) -> Result<crate::brief::Brief, String> {
    let mut brief = brief_of(
        store,
        config,
        &row.role,
        charter_path,
        subject,
        carried,
        owners,
        read_at,
        row.standup.is_some(),
    )?;
    if let Some(standup) = row.standup
        && subject.kind == SubjectKind::Topic
    {
        let read = |name: &str| {
            std::fs::read_to_string(config.jobs.briefs.join(name))
                .map_err(|error| error.to_string())
        };
        let text = read(crate::standup::BRIEF_FILE)?;
        let ask = read(crate::standup::ask_file(row.role == store.standup_chair()))?;
        let part = crate::standup::part(&text, &ask, standup, subject.id.unwrap_or_default())?;
        crate::standup::into_brief(&mut brief, part);
    }
    Ok(brief)
}

/// What `yard activation restore` prints for activation `id` after a
/// compaction (section 10): the brief as built now, with the subject header
/// in place of part 6, the sequence number the store was read at and the
/// record of the brief's fixed part the text carries
/// ([`crate::brief::Brief::fixed_record`]). It records nothing: the caller
/// records the compaction with [`restored`]
/// once the text has been printed, so a restore that never reached the
/// harness is not counted as one that did.
pub fn restore(store: &Store, config: &Config, id: i64) -> Result<(String, i64, String), String> {
    let row = store.activation(id).map_err(|error| error.to_string())?;
    let role = config.role(&row.role);
    let charter_path = role
        .charter
        .as_ref()
        .ok_or_else(|| format!("[roles.{}] names no charter", row.role))?;
    let subject = Subject::parse(&row.subject).map_err(|error| error.to_string())?;
    // Taken before the brief reads the store, as at a start.
    let shown_seq = store.write_seq().map_err(|error| error.to_string())?;
    // One text and no messages after it: the owner's posts are whole in it.
    let owners = Owners::default();
    let brief = activation_brief(
        store,
        config,
        &row,
        charter_path,
        subject,
        None,
        owners,
        shown_seq,
    )?;
    let text = crate::brief::restore(store, &role, &brief, subject)
        .map_err(|error| error.to_string())?
        + &store
            .restore_tail(row.session_id)
            .map_err(|error| error.to_string())?;
    let cheaper = store
        .hand_over(id)
        .map_err(|error| error.to_string())?
        .wake_model;
    // Which note a cheaper run has: an owner's thread adds to the plain one.
    let wake_key = match (
        cheaper,
        store
            .owner_thread_of(id)
            .map_err(|error| error.to_string())?,
    ) {
        (false, _) => wake_model::NORMAL,
        (true, Some(_)) => wake_model::OWNER_THREAD,
        (true, None) => "post",
    };
    let text = note_cheaper(config, text, wake_key)?;
    Ok((text, shown_seq, brief.fixed_record()))
}

/// Record the compaction of activation `id` that [`restore`]'s text put
/// state back after, with the context size before and after it from `hook`,
/// the hook's input as [`compaction_of`] reads it. True when it added the
/// record.
pub fn restored(
    store: &Store,
    id: i64,
    hook: &serde_json::Value,
    shown_seq: i64,
    fixed_hash: Option<&str>,
) -> Result<bool, String> {
    let (before, after, mark) = compaction_of(hook);
    store
        .record_compaction(&crate::store::Compaction {
            activation: id,
            before,
            after,
            mark,
            shown_seq,
            fixed_hash: fixed_hash.map(str::to_string),
        })
        .map_err(|error| error.to_string())
}

/// The context size before and after a compaction, and the harness's id
/// for it, from the `SessionStart` hook's input: its `before`, `after` and
/// `mark` when the caller has read them already, or else the last
/// `compact_boundary` line of the transcript at `transcript_path`
/// (`compactMetadata.preTokens` and `postTokens`), when no turn of the model
/// follows it. The mark is `turns:<n>`, the model's turns in the transcript:
/// the hook runs before the session's next turn, so every run for one
/// compaction sees the same count whether or not its boundary line is
/// written yet, and a later compaction, which needs a turn between, a
/// larger one. A hook input that leads to no transcript gives no mark, and
/// [`restored`] records no compaction for it.
pub fn compaction_of(hook: &serde_json::Value) -> (Option<u64>, Option<u64>, Option<String>) {
    let read = |value: &serde_json::Value| {
        (
            value["before"].as_u64(),
            value["after"].as_u64(),
            value["mark"].as_str().map(str::to_string),
        )
    };
    if hook.get("before").is_some() || hook.get("mark").is_some() {
        return read(hook);
    }
    let Some(path) = hook["transcript_path"].as_str() else {
        return (None, None, None);
    };
    let Ok(text) = std::fs::read_to_string(path) else {
        return (None, None, None);
    };
    let lines: Vec<&str> = text.lines().collect();
    let turns = lines
        .iter()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|line| line["type"] == "assistant")
        .count();
    let mark = Some(format!("turns:{turns}"));
    // The last boundary line, which is this compaction's only if no turn of
    // the model follows it: the hook runs before the session's next turn,
    // and when this compaction's own boundary is not written yet the last
    // one is an earlier compaction's, whose id and sizes are not this
    // one's.
    let boundary = lines.iter().enumerate().rev().find_map(|(at, line)| {
        line.contains("\"compact_boundary\"").then_some(())?;
        serde_json::from_str::<serde_json::Value>(line)
            .ok()
            .map(|value| (at, value))
    });
    let current = boundary.filter(|(at, _)| {
        !lines[at + 1..]
            .iter()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .any(|line| line["type"] == "assistant")
    });
    match current {
        Some((_, line)) => {
            let meta = &line["compactMetadata"];
            (
                meta["preTokens"].as_u64(),
                meta["postTokens"].as_u64(),
                mark,
            )
        }
        None => (None, None, mark),
    }
}

/// What the session-age rule says of resuming role session `session`, whose
/// last turn ran on `was`, on the model `name` (`crate::session_age`).
fn session_age(
    store: &Store,
    config: &Config,
    session: Option<&crate::store::RoleSession>,
    ended_at: Option<crate::types::Timestamp>,
    was: Option<&str>,
    recorded: Option<&str>,
    name: &str,
) -> Result<Verdict, String> {
    let serving = |model: Option<&str>| model.and_then(|model| config.harness_for(model));
    let next = serving(Some(name));
    let ttl = next.map_or(
        Duration::from_secs(harness::Driver::default_cache_ttl_secs("")),
        |(harness, table)| table.cache_ttl(harness),
    );
    let size = match session {
        Some(session) => store
            .session_transcript(session.id)
            .map_err(|error| error.to_string())?,
        None => None,
    };
    Ok(crate::session_age::decide(
        &crate::session_age::LastTurn {
            model: was,
            harness: serving(was).map(|(harness, _)| harness),
            at: session
                .and_then(|session| session.last_ended_at)
                .or(ended_at),
            size,
            lifetime: crate::session_age::recorded_lifetime(recorded),
        },
        &crate::session_age::NextTurn {
            model: Some(name),
            harness: next.map(|(harness, _)| harness),
            now: store.now(),
            ttl,
            max_tokens: config.jobs.role_resume_max_tokens,
        },
    ))
}

/// The handoff a role session started fresh for its size is sent: `before`'s
/// final text whole, and the unsettled findings of its ticket's PR. Also the
/// id of the activation whose final text the handoff carries whole, which the
/// brief then leaves out (`None` when the handoff carries no final text).
fn activation_handoff(store: &Store, before: &Activation) -> Result<(String, Option<i64>), String> {
    let final_text = before
        .log
        .as_deref()
        .and_then(|log| std::fs::read_to_string(log).ok())
        .unwrap_or_default();
    let carried = (!final_text.trim().is_empty()).then_some(before.id);
    let findings = match before.ticket {
        Some(ticket) => store
            .open_findings(ticket)
            .map_err(|error| error.to_string())?
            .into_iter()
            .map(|finding| (finding.id.0, finding.body))
            .collect(),
        None => Vec::new(),
    };
    let label = format!("A-{}", before.id);
    let handoff = crate::session_age::handoff(Some((&label, &final_text)), &findings);
    Ok((handoff, carried))
}

/// The run a new one of `row` goes by, and the run it takes over from: the
/// `unsettled` end it restarts, else its session's last, unless it starts
/// fresh because it takes over from a cheaper run.
fn run_before(
    store: &Store,
    row: &Activation,
    unsettled: Option<&Activation>,
) -> Result<(Option<Activation>, Option<i64>), String> {
    let handed_from = store
        .hand_over(row.id)
        .map_err(|error| error.to_string())?
        .handed_from;
    let before = match unsettled {
        Some(earlier) => Some(earlier.clone()),
        // Its restart goes on from it, as any run's does.
        None if handed_from.is_some() && row.retry_of.is_none() => None,
        None => store
            .session_before(row)
            .map_err(|error| error.to_string())?,
    };
    Ok((before, handed_from))
}

/// Record whether run `id` is on a cheaper model, as it starts, and take
/// the brief's note of one out when it moved to the normal model.
fn keep_model_note(
    store: &Store,
    config: &Config,
    id: i64,
    wake_key: &str,
    brief: &mut String,
) -> Result<(), String> {
    let cheaper = wake_key != wake_model::NORMAL;
    if !cheaper {
        let note = crate::briefs::shared(&config.jobs.briefs, crate::briefs::CHEAPER_RUN_FILE)?;
        *brief = brief.replace(&note, "");
    }
    store
        .set_on_wake_model(id, cheaper)
        .map_err(|error| error.to_string())
}

/// The brief a run of `row` starts from, and the handoff that follows it:
/// what `handed`, a run its session starts fresh for its size, and
/// `handed_from`, a cheaper run it takes over from, leave it.
fn start_brief(
    store: &Store,
    config: &Config,
    row: &Activation,
    charter_path: &Path,
    subject: Subject,
    (handed, handed_from): (Option<&Activation>, Option<i64>),
    read_at: i64,
) -> Result<(crate::brief::Brief, String), String> {
    let (mut handoff, mut carried) = match handed {
        Some(before) => activation_handoff(store, before)?,
        None => (String::new(), None),
    };
    // The fixed part between its two lines, as after every compaction.
    let mut owners = Owners::fresh(store, &row.role, subject).map_err(|error| error.to_string())?;
    if let Some(from) = handed_from {
        let (taken_over, taken, owner_posts) = handed_over(store, config, from)?;
        handoff = format!("{taken_over}\n\n{handoff}").trim_end().to_string();
        carried = carried.or(taken);
        owners
            .also(store, &row.role, &owner_posts)
            .map_err(|error| error.to_string())?;
    }
    let brief = activation_brief(
        store,
        config,
        row,
        charter_path,
        subject,
        carried,
        owners,
        read_at,
    )?;
    Ok((brief, handoff))
}

/// The prompt of a run started fresh: the brief, its handoff, that it is on a
/// cheaper model when `wake_key` says it is, then the owner's words that follow it.
fn start_text(
    config: &Config,
    brief: &crate::brief::Brief,
    handoff: &str,
    wake_key: &str,
) -> Result<String, String> {
    let text = brief.framed();
    let text = match handoff.is_empty() {
        true => text,
        false => format!("{}\n\n{handoff}", text.trim_end()),
    };
    Ok(brief.owners.close(note_cheaper(config, text, wake_key)?))
}

/// Record run `id` as running on `brief`, woken for `reason`, on a cheaper
/// model when `cheaper`.
/// That is written first, so that no message sent to the running run finds it
/// on the normal model when it is not.
fn mark_started(
    store: &Store,
    id: i64,
    cheaper: bool,
    brief: &crate::brief::Brief,
    mut started: Started,
    reason: &str,
) -> Result<(), String> {
    started.stable_hash = brief.stable_hash();
    started.lessons_applied = brief
        .lessons_always
        .iter()
        .chain(&brief.lessons_applied)
        .copied()
        .collect();
    started.lessons_left_out = brief.lessons_left_out.clone();
    store
        .set_on_wake_model(id, cheaper)
        .and_then(|()| store.mark_running_with_reason(id, &started, Some(reason)))
        .map_err(|error| error.to_string())?;
    Ok(())
}

/// `text`, saying that the run is on a cheaper model when it is, and in an
/// owner's thread how it hands up a correction.
fn note_cheaper(config: &Config, text: String, wake_key: &str) -> Result<String, String> {
    if wake_key == wake_model::NORMAL {
        return Ok(text);
    }
    let read = |name| crate::briefs::shared(&config.jobs.briefs, name);
    let mut note = read(crate::briefs::CHEAPER_RUN_FILE)?;
    if wake_key.starts_with(wake_model::OWNER_THREAD) {
        note = format!("{note}\n\n{}", read(crate::briefs::OWNER_THREAD_RUN_FILE)?);
    }
    Ok(format!("{}\n\n{note}", text.trim_end()))
}

/// What a run on the normal model, in the owner's thread of `root`, is told
/// of what cheaper runs posted there: empty with nothing to tell.
fn moved_thread(
    store: &Store,
    config: &Config,
    role: &str,
    root: i64,
    taking_over: bool,
) -> Result<String, String> {
    let answers = store
        .earlier_thread_answers(role, root, taking_over)
        .map_err(|error| error.to_string())?;
    if answers.is_empty() {
        return Ok(String::new());
    }
    let posts: Vec<String> = answers
        .iter()
        .map(|(id, body)| format!("P-{id}:\n{body}"))
        .collect();
    let part = crate::briefs::shared(&config.jobs.briefs, crate::briefs::THREAD_MOVED_FILE)?;
    Ok(part.replace("{{posts}}", &posts.join("\n\n")))
}

/// What a run is told of the run `from` it takes over from (D-1777-1 point
/// 3, D-1777-2): that run's final text and open findings, what it left open,
/// and each message that arrived for the normal model, whole. The owner's
/// words are not in yard's text: their posts come back by id.
fn handed_over(
    store: &Store,
    config: &Config,
    from: i64,
) -> Result<(String, Option<i64>, Vec<i64>), String> {
    let read = |name| crate::briefs::shared(&config.jobs.briefs, name);
    let before = store.activation(from).map_err(|error| error.to_string())?;
    let (handoff, carried) = activation_handoff(store, &before)?;
    let hand = store.hand_over(from).map_err(|error| error.to_string())?;
    let mut parts = vec![handoff, read(crate::briefs::HANDED_UP_FILE)?];
    if let Some(why) = hand.hand_up {
        parts.push(read(crate::briefs::HANDED_UP_WHY_FILE)?.replace("{{why}}", &why));
    }
    let messages = store
        .handed_messages(from)
        .map_err(|error| error.to_string())?;
    let mut owner_posts = Vec::new();
    let mut others = Vec::new();
    if !messages.is_empty() {
        parts.push(read(crate::briefs::HANDED_UP_MESSAGES_FILE)?);
    }
    for (id, text) in messages {
        let post = store.post(id).map_err(|error| error.to_string())?;
        match store.owners_own(&post).map_err(|error| error.to_string())? {
            true if owner_posts.contains(&id) => {}
            true => owner_posts.push(id),
            false => others.push(text),
        }
    }
    if !owner_posts.is_empty() {
        let ids: Vec<String> = owner_posts.iter().map(|id| format!("P-{id}")).collect();
        parts
            .push(read(crate::briefs::HANDED_UP_OWNER_FILE)?.replace("{{posts}}", &ids.join(", ")));
    }
    parts.extend(others);
    let parts: Vec<&str> = parts
        .iter()
        .map(|part| part.trim_end())
        .filter(|part| !part.is_empty())
        .collect();
    Ok((parts.join("\n\n"), carried, owner_posts))
}

/// The job of an activation: what it is told and nothing of a ticket's.
fn activation_spec(worktree: PathBuf, brief: String, activation: ActivationJob) -> JobSpec {
    JobSpec {
        edit: false,
        models: None,
        command: None,
        quota: Default::default(),
        not_harness: Vec::new(),
        head: None,
        builds: None,
        // No ticket: the key and order name ticket 0 (`Activation::job_key`).
        ticket: TicketId(0),
        ticket_kind: TicketKind::Task,
        kind: JobKind::Activation,
        worktree,
        brief,
        // An activation's brief is not a ticket's text: nothing to pin.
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
        lane: Default::default(),
        token_limit: None,
        // The activation's own token travels in `ActivationJob`; it is not a
        // lane's.
        token: None,
        activation: Some(activation),
        slot: None,
        build_only: false,
        failed_first: Vec::new(),
        compare_base: false,
    }
}

/// The prompt cache lifetime a run on the model `name` records.
fn prompt_cache_of(config: &Config, role: &Role, name: &str, reason: &str) -> Option<String> {
    (config.harness_for(name).map(|(harness, _)| harness) == Some("claude")).then(|| {
        role.wake_cache
            .entries()
            .into_iter()
            .find(|(key, _)| key == reason)
            .map(|(_, value)| value)
            .unwrap_or_else(|| role.prompt_cache_setting())
            .to_string()
    })
}

/// Put run `id`, not launched yet, on `normal`, in its row and in `spec`,
/// when its prompt gives an owner's post for the first time: that of the
/// session it would resume, `resumed`, else the brief, `fresh`.
#[allow(clippy::too_many_arguments)]
fn move_up_on_owner_words(
    store: &Store,
    config: &Config,
    role: &Role,
    id: i64,
    name: &str,
    normal: &Model,
    reason: &str,
    resumed: Option<(&str, &Owners)>,
    fresh: (&[i64], &Owners),
    spec: &mut JobSpec,
) -> Result<bool, String> {
    let (shown, text, owners) = match resumed {
        Some((prompt, owners)) => (crate::brief::shown_posts(prompt), prompt, owners),
        None => (fresh.0.to_vec(), spec.brief.as_str(), fresh.1),
    };
    if !wake_model::gives_new_owner_words(store, name, shown, text, owners)? {
        return Ok(false);
    }
    let model = normal.recorded();
    let prompt_cache = prompt_cache_of(config, role, &model, reason);
    store
        .set_activation_model(id, &model, &normal.family, prompt_cache.as_deref())
        .map_err(|error| error.to_string())?;
    if let Some(activation) = &mut spec.activation {
        activation.model = model;
        activation.prompt_cache = prompt_cache;
    }
    Ok(true)
}

/// Leave to the next sweep the reminders of `subject`'s batch that its brief
/// has no room for.
fn leave_over_reminders(store: &Store, role: &Role, subject: Subject) -> Result<(), String> {
    if let (Some(Wake::Reminders), Some(batch)) = (subject.wake, subject.id) {
        let over =
            crate::brief::reminders_over(store, role, batch).map_err(|error| error.to_string())?;
        store
            .leave_to_next_sweep(batch, &over)
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

/// Settle what a part of the shared sweep runs with, just before it starts:
/// those its brief has no room for go to a further part of the same boundary,
/// and the members that need the role's own model leave a cheaper run. Room
/// comes first: what leaves for it can be all that kept the models apart.
fn split_part(store: &Store, role: &Role, subject: Subject, normal: &Model) -> Result<(), String> {
    let (Some(Wake::Sweep), Some(batch)) = (subject.wake, subject.id) else {
        return Ok(());
    };
    let failed = |error: crate::store::StoreError| error.to_string();
    let over = crate::brief::sweep_over(store, role, batch).map_err(|error| error.to_string())?;
    store.split_part(batch, &over, false).map_err(failed)?;
    if let Some((_, marked)) = wake_model::part_choice(store, role, batch, normal)? {
        store.split_part(batch, &marked, true).map_err(failed)?;
    }
    store.record_part_members(batch).map_err(failed)
}

/// What a launched run's prompt leaves in its session.
struct SessionPrompt<'a> {
    activation: i64,
    wake_key: &'a str,
    revisions: &'a [(i64, i64)],
    fresh: bool,
    owners: &'a Owners,
    /// The run a one-line resume went on from.
    one_line: Option<&'a Activation>,
    /// The write and action cursors of a prompt that is not one line.
    cursor: (i64, i64),
    fixed_hash: String,
    shown_event: Option<i64>,
    handle: &'a str,
}

/// Every prompt stores the point it read the store at, the fixed part the
/// session now holds, the wake key of its model and the conversation it
/// went to.
fn record_session_prompt(
    store: &Store,
    session: &crate::store::RoleSession,
    prompt: SessionPrompt<'_>,
) -> Result<(), String> {
    store
        .set_session_wake_key(session.id, prompt.wake_key)
        .map_err(|error| error.to_string())?;
    store
        .record_post_deliveries(session.id, prompt.revisions, prompt.fresh)
        .map_err(|error| error.to_string())?;
    // Whether the session took the owner's messages is known when the run
    // ends (`Store::end_activation`).
    let given: Vec<i64> = prompt.owners.below.iter().map(|m| m.post).collect();
    store
        .record_owner_messages(session.id, prompt.activation, &given)
        .map_err(|error| error.to_string())?;
    // A one-line resume showed neither the new writes nor the brief's fixed
    // part: the cursor and hash stay where the session last held them, so
    // the next boundary carries what came since.
    let (seq, action, hash) = match prompt.one_line {
        Some(before) => (
            match session.shown_seq {
                Some(seq) => seq,
                None => store
                    .write_seq_at(before.started_at.unwrap_or(before.queued_at))
                    .map_err(|error| error.to_string())?,
            },
            store
                .shown_action(session, before)
                .map_err(|error| error.to_string())?,
            session
                .fixed_hash
                .clone()
                .or(before.stable_hash.clone())
                .unwrap_or_default(),
        ),
        None => (prompt.cursor.0, prompt.cursor.1, prompt.fixed_hash),
    };
    store
        .record_prompt(
            session.id,
            seq,
            prompt.shown_event,
            action,
            &hash,
            prompt.handle,
        )
        .map_err(|error| error.to_string())
}

/// The earlier run `row` restarts that is found by `retry_of`, not by a
/// shared session. The restart of an `unsettled` activation follows that one,
/// and resumes its conversation once with a one-line prompt (section 3); an
/// `improve` run has no session. Apart from `start` to keep its stack frame
/// under the lint's limit.
fn restarted_run(store: &Store, row: &Activation) -> Result<Option<Activation>, String> {
    let earlier = row
        .retry_of
        .map(|id| store.activation(id))
        .transpose()
        .map_err(|error| error.to_string())?;
    Ok(earlier.filter(|earlier| match earlier.end_reason {
        Some(EndReason::Unsettled) => true,
        // A timeout or first failed end whose session this restart does
        // not share (an `improve` run, a ticketless due or wake firing:
        // each is its own session) is found by `retry_of` too, and
        // resumed the same way; the rest go by their shared session.
        Some(EndReason::Timeout) => earlier.session_id != row.session_id,
        Some(EndReason::Failed) => {
            earlier.retry_of.is_none() && !earlier.resumed && earlier.session_id != row.session_id
        }
        _ => false,
    }))
}

/// Build `row`'s brief, record it with the row running, and start its job.
fn start(
    store: &Store,
    config: &Config,
    jobs: &dyn JobRunner,
    row: &Activation,
) -> Result<bool, String> {
    let role = config.role(&row.role);
    let charter_path = role
        .charter
        .as_ref()
        .ok_or_else(|| format!("[roles.{}] names no charter", row.role))?;
    let normal = role
        .model
        .as_ref()
        .and_then(|step| step.get(Tier::Normal).first())
        .ok_or_else(|| format!("[roles.{}] names no model", row.role))?;
    let subject = Subject::parse(&row.subject).map_err(|error| error.to_string())?;
    // The sequence number the prompt reads the store at, taken before it
    // reads anything: a write made while it is built, or while the
    // activation runs, is after it, so the session's next prompt has it
    // and none is skipped (section 10, `shown_seq`).
    let shown_seq = store.write_seq().map_err(|error| error.to_string())?;
    let shown_action = store.action_seq().map_err(|error| error.to_string())?;
    // Before the brief reads the decisions: one recorded while it is built is
    // stamped after `seen_at`, so the activation is refused until it reads it.
    store.mark_seen(row.id).map_err(|error| error.to_string())?;
    let key = row.job_key();
    // A Claude Code activation records its role's prompt cache lifetime, `1h`
    // when the role sets none; another harness records none (roles.md section 1).
    // The session this one belongs to and the activation of it this one
    // follows, and whether its harness conversation is resumed: only when
    // the session has one (none after `yard session reset`), after
    // `waiting`, `settled` or `interrupted`, or as the one restart of a
    // `timeout` or `failed` end, on the same model, with a job the runner
    // can resume (section 10, "Sessions"; D-172-1, 2). Any other follows it
    // with a fresh start from a full brief, which carries the earlier final
    // text.
    let session = row
        .session_id
        .map(|id| store.role_session(id))
        .transpose()
        .map_err(|error| error.to_string())?;
    let unsettled = restarted_run(store, row)?;
    // A run that takes over from a cheaper one goes on from none of its
    // session's: it starts fresh from the full brief (D-1777-2).
    let (before, handed_from) = run_before(store, row, unsettled.as_ref())?;
    // A batch's run is counted as having delivered each of its reminders, so
    // those its brief has no room for leave the batch before it is built.
    leave_over_reminders(store, &role, subject)?;
    split_part(store, &role, subject, normal)?;
    // The model, by what woke the run and what its session holds. A restart
    // whose session is new goes by the one it follows.
    let sessions = [
        row.session_id,
        unsettled.as_ref().and_then(|earlier| earlier.session_id),
    ];
    let choice = wake_model::choose(store, &role, row, subject, sessions, normal)?;
    let (model, mut wake_key) = (choice.model, choice.key);
    let name = model.recorded();
    let reason = wake_model::run_reason(store, row, subject)?;
    let owner_cache = choice.thread.and_then(|_| {
        role.owner_threads
            .as_ref()
            .and_then(|owner| owner.prompt_cache.as_ref())
    });
    let prompt_cache = if let Some(cache) = owner_cache {
        (config.harness_for(&name).map(|(harness, _)| harness) == Some("claude"))
            .then(|| cache.clone())
    } else {
        prompt_cache_of(config, &role, &name, &reason)
    };
    // Without the hooks that put state back, a session is never compacted
    // on purpose: one whose last turn read more than half the window starts
    // fresh, and so does one whose last turn's size is not known, since a
    // job's record does not always give it (section 10).
    let past_half = match (&before, role.compaction_hooks) {
        (Some(before), false) => store
            .activation_last_context(before.id)
            .map_err(|error| error.to_string())?
            .is_none_or(|context| context > role.compact_window_tokens / 2),
        _ => false,
    };
    // A session reset since (`job` cleared) is never resumed. The restart
    // of an `unsettled` end goes by that end's session, which an `improve`
    // run's restart does not share.
    let earlier_reset = match unsettled.as_ref().and_then(|earlier| earlier.session_id) {
        Some(id) => store
            .role_session(id)
            .map_err(|error| error.to_string())?
            .job
            .is_none(),
        None => false,
    };
    // The session-age rule (`crate::session_age`): another model or
    // harness starts fresh; past the harness's cache TTL, a transcript over
    // `[jobs] resume_max_tokens` starts fresh with a handoff. The one-line
    // resume of an `unsettled` end is aged by that end's own session, and
    // by its end time when it had none (an `improve` run).
    let aged = match &unsettled {
        Some(earlier) => earlier
            .session_id
            .map(|id| store.role_session(id))
            .transpose()
            .map_err(|error| error.to_string())?,
        None => session.clone(),
    };
    let age = match (&before, &aged, &unsettled) {
        (Some(before), aged, Some(_)) => Some(session_age(
            store,
            config,
            aged.as_ref(),
            before.ended_at,
            before.model.as_deref(),
            before
                .prompt_cache
                .as_deref()
                .filter(|_| owner_cache.is_none()),
            &name,
        )?),
        (Some(before), Some(aged), None) => Some(session_age(
            store,
            config,
            Some(aged),
            None,
            before.model.as_deref(),
            before
                .prompt_cache
                .as_deref()
                .filter(|_| owner_cache.is_none()),
            &name,
        )?),
        _ => None,
    };
    // The session-age rule decides: inside the TTL, or under the limit, a
    // session is resumed, whatever the window (D-tokens-1).
    let past_half = past_half && age != Some(Verdict::Resume);
    // The one restart of a `timeout` or `failed` end resumes its session,
    // with one line, under the same rules (section 3, How an activation
    // ends; D-tokens-1). Only a first failed end resumes: a later one, or a resume that failed, restarts
    // fresh: the resume may be what failed, and that fresh start keeps its
    // own restart (section 3, Resume). `compacted` lost its state and
    // always starts fresh.
    let stopped = before
        .as_ref()
        .filter(|before| row.retry_of == Some(before.id))
        .and_then(|before| match before.end_reason {
            Some(EndReason::Timeout) => Some(format!(
                "timeout after {} minutes",
                role.activation_max_minutes
            )),
            Some(EndReason::Failed) if before.retry_of.is_none() && !before.resumed => {
                Some("the job failed".to_string())
            }
            _ => None,
        });
    // A restart sent one line gets the owner's messages the ledger marks
    // unread beside it. When the run it would go on from is not known to
    // have used a token, its session may hold nothing at all: the restart
    // is a fresh one, which gives them (section 10, The owner's words).
    let words_unread = match &unsettled {
        Some(earlier) if earlier.tokens.unwrap_or(0) == 0 => {
            !Owners::fresh(store, &row.role, subject)
                .map_err(|error| error.to_string())?
                .below
                .is_empty()
        }
        _ => false,
    };
    let unseen = config
        .harness_for(&name)
        .and_then(|(name, _)| harness::Driver::named(name))
        .is_some_and(|driver| driver.role_capabilities().compaction == harness::Compaction::Unseen);
    // Held messages are resumed within the same job by the supervisor.
    let resume = before
        .as_ref()
        .filter(|_| !past_half && (!unseen || row.retry_of.is_some()))
        .and_then(|before| {
            let session = match (&unsettled, &session) {
                (Some(_), _) if earlier_reset || words_unread => return None,
                (Some(_), _) => None,
                (None, Some(session)) if session.job.is_some() => Some(session),
                (None, _) => return None,
            };
            let ended_well = unsettled.is_some()
                || stopped.is_some()
                || matches!(
                    before.end_reason,
                    Some(EndReason::Waiting | EndReason::Settled | EndReason::Interrupted)
                );
            let handle = before.handle.clone().map(JobHandle)?;
            (ended_well
                && age == Some(Verdict::Resume)
                && before.model.as_deref() == Some(name.as_str())
                && jobs.same_harness(&handle, &name)
                && jobs.can_resume(&handle))
            .then_some((before, session, handle))
        });
    // A stand-up turn whose topic session has no conversation yet, and none
    // reset (`yard session reset` and an unrestored compaction both stamp
    // `reset_at`: each asks for a fresh start), goes on from the role's
    // `improve` run of that stand-up when the run ended `settled` within the
    // harness's cache TTL, on the same model and harness: the topic session
    // adopts that conversation as its job (section 4).
    let adopt = match (&resume, row.standup, &session) {
        (None, Some(standup), Some(session))
            if !unseen
                && subject.kind == SubjectKind::Topic
                && session.job.is_none()
                && session.reset_at.is_none() =>
        {
            improve_to_adopt(store, config, jobs, &role, standup, &row.role, normal)?
        }
        _ => None,
    };
    // A session the rule starts fresh for its size is sent its own final
    // text whole and the PR's unsettled findings, not the cut final text
    // alone of the returning-subject block: the brief leaves that copy out
    // (`carried`), so the text is not sent twice.
    let handed = match (&before, age) {
        (Some(before), Some(Verdict::Handoff)) => Some(before),
        _ => None,
    };
    let (brief, handoff) = start_brief(
        store,
        config,
        row,
        charter_path,
        subject,
        (handed, handed_from),
        shown_seq,
    )?;
    if store
        .skip_empty_batch_activation(row.id)
        .map_err(|error| error.to_string())?
    {
        return Ok(false);
    }
    let mut handoff = handoff;
    if let Some(root) = choice.thread {
        let normal_name = normal.recorded();
        if wake_key == wake_model::NORMAL {
            let part = moved_thread(store, config, &row.role, root, handed_from.is_some())?;
            handoff = format!("{handoff}\n\n{part}").trim().to_string();
        }
        if choice.required {
            store
                .record_required_move(&row.role, root, row.id, &normal_name)
                .map_err(|error| error.to_string())?;
        }
        store
            .set_owner_thread(row.id, root, &normal_name)
            .map_err(|error| error.to_string())?;
    }
    let text = start_text(config, &brief, &handoff, &wake_key)?;
    let owner_messages = brief.owners.texts();
    let token = crate::service::actor::generate(Kind::Role)
        .map_err(|_| "no random bytes for a token".to_string())?;
    // A role with an account of its own runs there: its token is good only
    // from that account, and a runner that cannot be reached fails the start
    // before anything is recorded of it (roles.md section 7).
    let account = match &role.account {
        Some(account) => Some(
            crate::accounts::user(account)
                .ok_or_else(|| {
                    format!(
                        "[roles.{}] account {account}: this host has no such user",
                        row.role
                    )
                })?
                .0,
        ),
        None => None,
    };
    jobs.ready(&key).map_err(|error| error.to_string())?;
    mark_started(
        store,
        row.id,
        wake_key != wake_model::NORMAL,
        &brief,
        Started {
            key: key.clone(),
            model: Some(name.clone()),
            family: Some(model.family.clone()),
            brief_bytes: text.len() + owner_messages.iter().map(String::len).sum::<usize>(),
            stable_bytes: brief.stable_bytes,
            resumes: before
                .as_ref()
                .map(|before| before.id)
                .or(adopt.as_ref().map(|(run, _)| run.id)),
            prompt_cache: prompt_cache.clone(),
            ..Started::default()
        },
        &reason,
    )?;
    // Valid while the activation runs; the supervisor's limit bounds it.
    let expires = store
        .now()
        .plus(Duration::from_secs((role.activation_max_minutes + 1) * 60));
    store
        .issue_activation_token_for(
            row.id,
            &row.role,
            &crate::service::actor::hash(&token),
            expires,
            account,
        )
        .map_err(|error| error.to_string())?;
    let worktree = activation_dir(charter_path, &row.role, &config.jobs.state);
    std::fs::create_dir_all(&worktree)
        .map_err(|error| format!("{}: {error}", worktree.display()))?;
    hook_settings(&worktree, role.compaction_hooks)?;
    // Every activation's reviewer is given the owner's auto-mode rules and
    // the authority file, read now, so an owner's edit is in the next
    // launch (roles.md section 1). An activation never starts without them.
    let auto_mode_settings = crate::config::auto_mode::settings(&config.authority)?;
    let mut spec = activation_spec(
        worktree,
        text,
        ActivationJob {
            warm_up: false,
            outputs: None,
            id: row.id,
            model: name.clone(),
            // The engine stops it at `activation_max_minutes`; the
            // supervisor's limit, a minute later, holds while yardd is down.
            timeout_ms: (role.activation_max_minutes + 1) * 60_000,
            token,
            compact_window_tokens: role.compact_window_tokens,
            command_output_max_chars: role.command_output_max_chars,
            prompt_cache: prompt_cache.clone(),
            role_tools: role.tools.clone(),
            auto_mode_settings: Some(auto_mode_settings),
            owner_messages,
        },
    );
    // A resume that fails starts fresh, from the full brief.
    let held_event = session.as_ref().and_then(|held| held.shown_event);
    let adopted = adopt
        .as_ref()
        .map(|(run, _)| run.stable_hash.clone().unwrap_or_default());
    // What a resume prompt goes on from: `before` in session `held`.
    let resuming = |before: &Activation, held: &crate::store::RoleSession| {
        // A session from before the cursor was kept has read the store up to
        // its last start.
        let cursor = match held.shown_seq {
            Some(seq) => seq,
            None => store
                .write_seq_at(before.started_at.unwrap_or(before.queued_at))
                .map_err(|error| error.to_string())?,
        };
        Ok::<_, String>(crate::brief::Resuming {
            id: before.id,
            end_reason: crate::cli::word(&before.end_reason).unwrap_or_default(),
            ended_at: before.ended_at.unwrap_or(before.queued_at),
            session: held.id,
            shown_seq: cursor,
            read_at: shown_seq,
            shown_event: held.shown_event,
            shown_action: store
                .shown_action(held, before)
                .map_err(|error| error.to_string())?,
            fixed_hash: held.fixed_hash.clone().or(before.stable_hash.clone()),
        })
    };
    // A resume prompt, saying as a brief does that its run is on a cheaper
    // model, then ending on the owner's words that follow it.
    let noted = wake_key.clone();
    let close = |owners: &Owners, text: String| -> Result<String, String> {
        Ok(owners.close(note_cheaper(config, text, &noted)?))
    };
    let mut attempt = match resume {
        Some((before, session, from)) => {
            // A one-line prompt still carries the met commitments no cleanly
            // ended run was told of (section 2a, D-1475-1).
            let with_met = |line: String| -> Result<String, String> {
                let met = crate::brief::met_part(store, &row.role, &role)
                    .map_err(|error| error.to_string())?;
                Ok(match met.is_empty() {
                    true => line,
                    false => format!("{line}\n\n{met}"),
                })
            };
            // Set when the session gets only the one line: it saw nothing new.
            let mut one_line = session.is_none().then(|| before.clone());
            let (prompt, listed, owners) = match session {
                None => {
                    let line = match stopped.as_deref() {
                        Some(reason) => crate::brief::stopped_prompt(subject, row.ticket, reason),
                        None => crate::brief::unsettled_prompt(subject, row.ticket),
                    };
                    if let Some(earlier) = before.session_id {
                        store
                            .record_sent_posts(earlier, before.id)
                            .map_err(|error| error.to_string())?;
                    }
                    // Posts for the role's information that no run was shown
                    // are in its next run, this one: the usual resume prompt
                    // then follows the line, and the cursor moves.
                    let informs = !subject.kind.own_brief()
                        && !store
                            .unshown_fyi(&row.role, shown_seq)
                            .map_err(|error| error.to_string())?
                            .is_empty();
                    // The earlier run's own session, which this restart may
                    // not share, says what its conversation holds and what
                    // it did not take.
                    match before.session_id {
                        Some(earlier) if informs => {
                            let held = store
                                .role_session(earlier)
                                .map_err(|error| error.to_string())?;
                            let last = resuming(before, &held)?;
                            let (prompt, listed, owners) = crate::brief::resume_prompt_shown(
                                store, &row.role, &role, &brief, subject, &last,
                            )
                            .map_err(|error| error.to_string())?;
                            one_line = None;
                            let prompt = format!("{line}\n\n{prompt}");
                            (close(&owners, prompt)?, listed, owners)
                        }
                        Some(earlier) => {
                            let owners = Owners::unread(store, &row.role, earlier)
                                .map_err(|error| error.to_string())?;
                            (close(&owners, with_met(line)?)?, held_event, owners)
                        }
                        None => (
                            close(&Owners::default(), with_met(line)?)?,
                            held_event,
                            Owners::default(),
                        ),
                    }
                }
                Some(session) => {
                    // What the last run was sent while it ran is in its
                    // conversation, as what its prompts gave is.
                    store
                        .record_sent_posts(session.id, before.id)
                        .map_err(|error| error.to_string())?;
                    let last = resuming(before, session)?;
                    // The restart of a stopped run is sent one line when it
                    // missed nothing: no event on the subject while it ran
                    // or queued, no write to the store after its cursor (a
                    // decision another session recorded included). Else the
                    // usual resume prompt follows the line.
                    let line = stopped
                        .as_deref()
                        .map(|reason| crate::brief::stopped_prompt(subject, row.ticket, reason));
                    let unseen = line.is_some()
                        && (before.again
                            || match (row.ticket, session.shown_event) {
                                (Some(ticket), Some(shown)) => store
                                    .events(ticket)
                                    .map_err(|error| error.to_string())?
                                    .iter()
                                    .any(|event| event.seq > shown),
                                _ => false,
                            }
                            || !store
                                .edited_session_posts(session.id)
                                .map_err(|error| error.to_string())?
                                .is_empty()
                            || !store
                                .posts_unread(session.id)
                                .map_err(|error| error.to_string())?
                                .is_empty()
                            || !store
                                .written_after(last.shown_seq)
                                .map_err(|error| error.to_string())?
                                .is_empty());
                    match line {
                        Some(line) if !unseen => {
                            one_line = Some(before.clone());
                            (
                                close(&Owners::default(), with_met(line)?)?,
                                held_event,
                                Owners::default(),
                            )
                        }
                        line => {
                            let (prompt, listed, owners) = crate::brief::resume_prompt_shown(
                                store, &row.role, &role, &brief, subject, &last,
                            )
                            .map_err(|error| error.to_string())?;
                            let prompt = match line {
                                Some(line) => format!("{line}\n\n{prompt}"),
                                None => prompt,
                            };
                            (close(&owners, prompt)?, listed, owners)
                        }
                    }
                }
            };
            // The cursor moves only to an event the prompt lists.
            Some((
                before.id,
                from,
                prompt,
                listed.or(session.as_ref().and_then(|held| held.shown_event)),
                one_line,
                owners,
            ))
        }
        // The adopt prompt lists no events: the cursor stays where it was.
        None => match adopt {
            Some((run, from)) => Some((
                run.id,
                from,
                close(&brief.owners, crate::standup::adopt_prompt(run.id, &brief))?,
                session.as_ref().and_then(|s| s.shown_event),
                None,
                brief.owners.clone(),
            )),
            None => None,
        },
    };
    // The owner's words move a run to the role's `model` when its prompt
    // gives one for the first time, judged now that the prompt is built. In
    // an owner's thread they are what the cheaper model is there for.
    if wake_key != wake_model::NORMAL
        && !wake_key.starts_with(wake_model::OWNER_THREAD)
        && move_up_on_owner_words(
            store,
            config,
            &role,
            row.id,
            &row.role,
            normal,
            &reason,
            attempt
                .as_ref()
                .map(|(_, _, prompt, _, _, owners)| (prompt.as_str(), owners)),
            (&brief.posts, &brief.owners),
            &mut spec,
        )?
    {
        // Another model: a fresh start from the full brief.
        attempt = None;
        wake_key = wake_model::NORMAL.to_string();
    }
    keep_model_note(store, config, row.id, &wake_key, &mut spec.brief)?;
    let resumed = attempt.and_then(|(from_id, from, prompt, event, one_line, owners)| {
        // The one line shows no decision: the session has read what the
        // earlier activation had, no more. The horizon moves before the
        // resumed job can run a command, and goes back if it never runs.
        let prior = match &one_line {
            Some(before) => match store.carry_seen(row.id, before.id) {
                Ok(prior) => Some(prior),
                Err(error) => {
                    eprintln!(
                        "yardd: resuming A-{from_id} for A-{}: {error}; starting it fresh",
                        row.id
                    );
                    return None;
                }
            },
            None => None,
        };
        // Its own owner posts, not the ones a fresh start is given.
        let mut resumed = spec.clone();
        if let Some(activation) = &mut resumed.activation {
            activation.owner_messages = owners.texts();
        }
        match jobs.resume(&key, &from, &resumed, &prompt) {
            Ok(handle) => Some((handle, prompt, event, one_line, owners)),
            Err(error) => {
                eprintln!(
                    "yardd: resuming A-{from_id} for A-{}: {error}; starting it fresh",
                    row.id
                );
                if let Some(prior) = prior
                    && let Err(error) = store.restore_seen(row.id, prior)
                {
                    eprintln!(
                        "yardd: A-{}: restoring its decision horizon: {error}",
                        row.id
                    );
                }
                None
            }
        }
    });
    // An adopted improve conversation holds the run's fixed part, not this
    // brief's: a later turn sends this one as changed.
    let fixed_hash = match (&resumed, adopted) {
        (Some(_), Some(hash)) => hash,
        _ => brief.fixed_record(),
    };
    let fresh = resumed.is_none();
    let (handle, mut shown, mut revisions, shown_event, one_line, owners, given) = match resumed {
        Some((handle, prompt, event, one_line, owners)) => {
            store
                .set_activation_resumed(row.id)
                .map_err(|error| error.to_string())?;
            (
                handle,
                crate::brief::shown_posts(&prompt),
                crate::brief::delivered_post_revisions(store, &prompt)
                    .map_err(|error| error.to_string())?,
                event,
                one_line,
                owners,
                prompt,
            )
        }
        None => (
            jobs.start(&key, &spec).map_err(|error| error.to_string())?,
            brief.posts.clone(),
            crate::brief::delivered_post_revisions(store, &spec.brief)
                .map_err(|error| error.to_string())?,
            brief.shown_event,
            None,
            brief.owners.clone(),
            spec.brief.clone(),
        ),
    };
    for message in &owners.below {
        if !shown.contains(&message.post) {
            shown.push(message.post);
        }
    }
    revisions.extend(owners.revisions());
    store
        .set_activation_handle(row.id, &handle.0)
        .map_err(|error| error.to_string())?;
    // The job is launched: this is a restart of what a failed-activation
    // alert was about.
    store
        .activation_restarted(row.id)
        .map_err(|error| error.to_string())?;
    if let Some(session) = &session {
        record_session_prompt(
            store,
            session,
            SessionPrompt {
                activation: row.id,
                wake_key: &wake_key,
                revisions: &revisions,
                fresh,
                owners: &owners,
                one_line: one_line.as_ref(),
                cursor: (shown_seq, shown_action),
                fixed_hash,
                shown_event,
                handle: &handle.0,
            },
        )?;
    }
    // The met commitments this run was told of, used up if it ends cleanly.
    let listed: Vec<i64> = store
        .unlisted_met(&row.role)
        .map_err(|error| error.to_string())?
        .iter()
        .filter(|commitment| given.contains(&crate::brief::met_line(commitment)))
        .map(|commitment| commitment.id)
        .collect();
    store
        .record_met_listings(row.id, &listed)
        .map_err(|error| error.to_string())?;
    // The role has the posts its brief or prompt shows once its job runs.
    store
        .pick_up(&row.role, &shown)
        .map_err(|error| error.to_string())?;
    Ok(true)
}

/// How long the prompt cache of the harness serving `model` keeps a
/// session after its last turn, including any configured override.
fn cache_ttl(config: &Config, model: &str) -> Duration {
    config.harness_for(model).map_or_else(
        || Duration::from_secs(harness::Driver::default_cache_ttl_secs("")),
        |(name, table)| table.cache_ttl(name),
    )
}

/// The `improve` run of stand-up `standup` whose conversation `name`'s
/// stand-up turn goes on from, with its job: the role's newest ended run,
/// when it ended `settled` and its harness last ran it within the cache TTL
/// of the harness serving `model`, on that model and harness, with a job
/// the runner can resume and, without the compaction hooks, a last turn of
/// at most half the window (section 4). None otherwise: the turn starts
/// fresh.
fn improve_to_adopt(
    store: &Store,
    config: &Config,
    jobs: &dyn JobRunner,
    role: &crate::config::Role,
    standup: i64,
    name: &str,
    model: &crate::config::Model,
) -> Result<Option<(Activation, JobHandle)>, String> {
    let Some(run) = store
        .standup_improve_run(standup, name)
        .map_err(|error| error.to_string())?
    else {
        return Ok(None);
    };
    // Five minutes when the run recorded `5m`, whatever the role sets now;
    // else the harness's (section 1).
    let ttl = crate::session_age::recorded_lifetime(run.prompt_cache.as_deref())
        .unwrap_or_else(|| cache_ttl(config, &model.model));
    let past_half = match role.compaction_hooks {
        false => store
            .activation_last_context(run.id)
            .map_err(|error| error.to_string())?
            .is_none_or(|context| context > role.compact_window_tokens / 2),
        true => false,
    };
    let Some(handle) = run.handle.clone().map(JobHandle) else {
        return Ok(None);
    };
    // The harness's last turn, as its supervisor wrote the job's end: not
    // `run.ended_at`, which is when `yardd` read the end, later after a
    // restart. Unknown is not warm.
    let warm = jobs
        .finished_at(&handle)
        .is_some_and(|at| at.plus(ttl) >= store.now());
    let adopt = run.end_reason == Some(EndReason::Settled)
        && warm
        && jobs.same_harness(&handle, &model.model)
        && !past_half
        && run.model.as_deref() == Some(model.recorded().as_str())
        && jobs.can_resume(&handle);
    Ok(adopt.then_some((run, handle)))
}

/// The settings file in an activation's directory that holds the hooks.
pub const HOOK_SETTINGS: &str = ".claude/settings.json";
/// The hook commands `yardd` writes, each found again by this start.
const HOOK_COMMANDS: [(&str, Option<&str>, &str); 2] = [
    ("PreCompact", None, "yard activation compact-note"),
    ("SessionStart", Some("compact"), "yard activation restore"),
];

/// Write the harness's hook settings into `dir`, the directory a role's
/// activations run in, so `yard activation compact-note` runs before a
/// compaction and `yard activation restore` after one (section 10). With
/// `on` false they are taken out. Every other setting and hook in the file
/// is kept, and a file that already holds them is not written. No setting
/// of the role's account is touched.
pub fn hook_settings(dir: &Path, on: bool) -> Result<(), String> {
    use serde_json::{Map, Value, json};
    let path = dir.join(HOOK_SETTINGS);
    let failed = |error: &dyn std::fmt::Display| format!("{}: {error}", path.display());
    let read = match std::fs::read_to_string(&path) {
        Ok(text) => Some(serde_json::from_str::<Value>(&text).map_err(|e| failed(&e))?),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(failed(&error)),
    };
    if read.is_none() && !on {
        return Ok(());
    }
    let mut settings = read.clone().unwrap_or_else(|| json!({}));
    let Some(object) = settings.as_object_mut() else {
        return Err(failed(&"not a JSON object"));
    };
    let hooks = object
        .entry("hooks")
        .or_insert_with(|| Value::Object(Map::new()));
    let Some(hooks) = hooks.as_object_mut() else {
        return Err(failed(&"its hooks are not a JSON object"));
    };
    let ours = |hook: &Value| {
        HOOK_COMMANDS
            .iter()
            .any(|(_, _, command)| hook["command"] == *command)
    };
    for (event, matcher, command) in HOOK_COMMANDS {
        let list = hooks
            .entry(event)
            .or_insert_with(|| Value::Array(Vec::new()));
        let Some(list) = list.as_array_mut() else {
            return Err(failed(&format!("its {event} hooks are not a list")));
        };
        // Only yard's own commands come out: another command in the same
        // entry, and the entry's matcher, stay.
        for entry in list.iter_mut() {
            if let Some(commands) = entry["hooks"].as_array_mut() {
                commands.retain(|hook| !ours(hook));
            }
        }
        list.retain(|entry| {
            entry["hooks"]
                .as_array()
                .is_none_or(|hooks| !hooks.is_empty())
        });
        if on {
            let mut entry = json!({"hooks": [{"type": "command", "command": command}]});
            if let Some(matcher) = matcher {
                entry["matcher"] = json!(matcher);
            }
            list.push(entry);
        }
        if list.is_empty() {
            hooks.remove(event);
        }
    }
    if read.as_ref() == Some(&settings) {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| failed(&e))?;
    }
    let text = serde_json::to_string_pretty(&settings).map_err(|e| failed(&e))? + "\n";
    // Renamed into place, so a job starting beside this one never reads half
    // a file.
    let temp = path.with_extension(format!("json.{}.tmp", std::process::id()));
    std::fs::write(&temp, text).map_err(|e| failed(&e))?;
    std::fs::rename(&temp, &path).map_err(|e| failed(&e))
}

/// The directory `yardd` owns for `role`'s activations, where the hook
/// settings sit (section 10): one per role, so a role with the hooks off
/// never takes them from another, and never the charters' own directory.
pub fn activation_dir(charter: &Path, role: &str, state: &Path) -> std::path::PathBuf {
    charter
        .parent()
        .map_or_else(|| state.to_path_buf(), Path::to_path_buf)
        .join(".activations")
        .join(role)
}

#[cfg(test)]
mod tests;
