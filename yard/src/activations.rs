//! `yardd`'s activation engine (`docs/design/roles.md`, sections 3 and 5;
//! ticket R5). On each tick it ends the running activations whose job
//! ended, was asked to stop or ran past `activation_max_minutes`, then
//! starts the queued ones the store says may start: it builds each brief,
//! records it, and starts the job as kind `activation` on `[service] host`.
//! What starts and how one ended are the store's rules
//! ([`Store::startable_activations`], [`Store::end_activation`]).
//!
//! Holds: Activations started by the dispatcher's tick as job kind
//! `activation`, ended with a reason read from the store. Brief construction
//! and restoration live in `activations/brief.rs`; starting runs lives in
//! `activations/start.rs`.
//!
//! Edit it for: `yard activation start`, `stop` (`docs/design/roles.md`,
//! sections 3, 5, 6, 7 and 8).

use std::path::Path;
use std::time::Duration;

use crate::config::Config;
#[cfg(test)]
use crate::ports::job_runner::JobKind;
use crate::ports::job_runner::{JobHandle, JobRunner, JobState};
#[cfg(test)]
use crate::store::Subject;
use crate::store::{Activation, ActivationState, Ended, Exit, Store, StoreError};
#[cfg(test)]
use crate::types::TicketId;

mod brief;
pub(crate) mod edit;
mod helpers;
mod hold_alert;
pub(crate) mod host_fit;
mod lost_host;
mod moves;
pub(crate) mod pick_host;
mod remote;
mod start;
#[cfg(test)]
pub(crate) use helpers::slot_checkout;
pub(crate) use remote::remote_role;
pub(crate) use tool_check::machine_key;
mod start_failure;
mod tool_check;
mod wake_model;
mod warm;
pub(crate) use wake_model::next_thread_model;
#[cfg(test)]
pub(crate) use warm::deny_every_tool;

#[cfg(test)]
pub(crate) use brief::brief_of;
#[allow(unused_imports)] // Preserve the crate-visible path for existing callers.
pub(crate) use brief::{add_preflight, shared_layout};
pub(crate) use brief::{compaction_of, restore, restored};
pub(crate) use edit::{
    EditAsk, edit_output, finish_edit, remove_edit_worktree, run_edit_helper, wait_edit,
};
#[cfg(test)]
use helpers::{HELPER_START_GRACE, settle_started};
pub(crate) use helpers::{
    SlotPlace, cancel_helper, helper_output, helper_read, may_run_as_caller, may_take_slot,
    poll_caller_helpers, run_caller_helper, run_caller_slot_helper, run_helper, run_slot_helper,
    sweep_slot_helpers, wait_helper,
};
use helpers::{cancel_helpers, poll_helpers};
#[cfg(test)]
use start::cache_ttl;
use start::{activation_spec, note_cheaper, start};

/// One pass: queue the self-improvement runs and status notes that are due, end what
/// ended, then start what may start. Returns the ids
/// started. A row that cannot be ended or started is logged and left for
/// the next tick; a start that fails before its job could launch ends the
/// row `failed`, and one that fails after leaves it to be recovered by key.
/// `facts` says how each machine a role lists is now.
pub(crate) fn tick_on(
    store: &Store,
    config: &Config,
    jobs: &dyn JobRunner,
    facts: &pick_host::Facts,
) -> Result<Vec<i64>, StoreError> {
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
        remote::reopen(store, jobs, &row);
        // Observation follows the runner's durable job mark, not today's
        // account configuration. Route binding is a launch-only gate.
        // A helper that ended is recorded whether or not anyone waits on
        // it: its usage counts against the role's day.
        if let Err(error) = poll_helpers(store, jobs, row.id) {
            eprintln!("yardd: helper jobs of activation A-{}: {error}", row.id);
        }
        if let Err(error) = end_if_over(store, config, jobs, &row) {
            eprintln!("yardd: ending activation A-{}: {error}", row.id);
            moves::unconfirmed(store, &row, &error)?;
        }
    }
    // The chief's and the owner token's helpers, and kept helpers whose
    // activation has ended, which no activation polls: recorded as they end,
    // so they count in the caller's figures.
    if let Err(error) = poll_caller_helpers(store, jobs) {
        eprintln!("yardd: helper jobs with no running activation: {error}");
    }
    // Before any start and before a kept helper's end wakes its role: a
    // thread's machine changes only once its old jobs are confirmed ended.
    if let Err(error) = moves::drive(store, jobs) {
        eprintln!("yardd: role moves: {error}");
    }
    // A kept helper that ended while its role was reading it, when the
    // reader is gone and its hold has run out.
    if let Err(error) = store.wake_ended_kept() {
        eprintln!("yardd: commitments on kept helper jobs: {error}");
    }
    // Ended batches release unanswered members before this boundary's sweep.
    store.sweep_roles()?;
    tool_check::collect(store, config)?;
    tool_check::old_sign_ins(store, config)?;
    let mut versions = tool_check::Versions::new();
    let mut started = Vec::new();
    let mut picker = pick_host::Picker::new(facts);
    for row in store.unplaced_activations()? {
        store.settle_placement(&row)?;
    }
    // Work no machine of its role's list can take leaves its capacity to
    // other work, so each pass that finds some looks again for what may
    // start without it.
    let mut waiting = lost_host::pass(store, config, jobs, facts, &mut picker, &mut versions)?;
    let mut tried = waiting.clone();
    loop {
        let known = waiting.len();
        for row in store.startable_besides(&waiting)? {
            if !tried.insert(row.id) {
                continue;
            }
            // A previous launch in this same batch may have tripped the hold.
            if let Some(placed) = store.placed(row.id)?
                && store.activations_held_on(&placed.host)?
            {
                continue;
            }
            match start(store, config, jobs, &row, &mut versions, &mut picker) {
                Ok(true) => {
                    let host = store.activation_placement(row.id)?.host;
                    if host != config.service.host {
                        store.clear_remote_activation_holds(&row.role, &host)?;
                    }
                    started.push(row.id);
                }
                Ok(false) => {
                    if store.placed(row.id)?.is_none() {
                        waiting.insert(row.id);
                    }
                }
                // A move asked for during this start holds it, unlaunched.
                Err(_)
                    if store.activation(row.id)?.state == ActivationState::Queued
                        && store.held_by_move(&row)? => {}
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
                        store.end_activation(
                            row.id,
                            failed,
                            &start_failure::ended(config, row.id),
                        )?;
                    }
                }
            }
        }
        if waiting.len() == known {
            break;
        }
    }
    // What kept one from a machine earlier is not why it waits now.
    for row in store.unplaced_activations()? {
        if !waiting.contains(&row.id) {
            store.hold_activation(row.id, None)?;
        }
    }
    // Reconcile held remote starts after observing all of this pass's attempts.
    hold_alert::reconcile(store, config, &started)?;
    // After the starts, so a session started now counts as the cache's use.
    warm::pass(store, config, jobs);
    Ok(started)
}

/// [`tick_on`] with every machine connected, read and of no known system.
#[cfg(test)]
pub(crate) fn tick(
    store: &Store,
    config: &Config,
    jobs: &dyn JobRunner,
) -> Result<Vec<i64>, StoreError> {
    let free = host_fit::HostNow {
        connected: true,
        unread: false,
        memory: None,
        down_since: None,
    };
    tick_on(store, config, jobs, &|_| (free.clone(), None))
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
        (Some(handle), false) => store
            .heed_remover(jobs.wait_for(handle, Duration::ZERO))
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
            let (read, cut) = read_cut(store, jobs, handle)?;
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
    // A move waits for a confirmed end: an accepted stop is not one.
    if let Some(handle) = &handle
        && store
            .stopped_by_move(row.id)
            .map_err(|error| error.to_string())?
        && store
            .heed_remover(jobs.wait_for(handle, Duration::ZERO))
            .map_err(|error| error.to_string())?
            .is_none()
    {
        return Err(format!(
            "session job of A-{} is not confirmed ended",
            row.id
        ));
    }
    let (ended, seen) = match (ended, &handle) {
        (Some(ended), _) => ended,
        (None, Some(handle)) => read(store, jobs, handle)?,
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
fn read(
    store: &Store,
    jobs: &dyn JobRunner,
    handle: &JobHandle,
) -> Result<(Ended, Option<u32>), String> {
    read_cut(store, jobs, handle).map(|(read, _)| read)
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
    store: &Store,
    jobs: &dyn JobRunner,
    handle: &JobHandle,
) -> Result<((Ended, Option<u32>), bool), String> {
    let result = store
        .heed_remover(jobs.result(handle))
        .map_err(|error| error.to_string())?;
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

/// The settings file in an activation's directory that holds the hooks.
pub(crate) const HOOK_SETTINGS: &str = ".claude/settings.json";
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
pub(crate) fn hook_settings(dir: &Path, on: bool) -> Result<(), String> {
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
pub(crate) fn activation_dir(charter: &Path, role: &str, state: &Path) -> std::path::PathBuf {
    charter
        .parent()
        .map_or_else(|| state.to_path_buf(), Path::to_path_buf)
        .join(".activations")
        .join(role)
}

#[cfg(test)]
mod tests;
