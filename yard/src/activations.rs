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

use std::path::Path;
use std::time::Duration;

use crate::config::Config;
use crate::ports::job_runner::{ActivationJob, JobHandle, JobKind, JobRunner, JobSpec, JobState};
use crate::service::actor::Kind;
use crate::session_age::Verdict;
use crate::store::{
    Activation, ActivationState, EndReason, Ended, Exit, Started, Store, StoreError, Subject,
    SubjectKind, TicketKind,
};
use crate::types::{TicketId, Tier};

mod edit;
mod helpers;

pub use edit::{EditAsk, edit_output, finish_edit, run_edit_helper, wait_edit};
#[cfg(test)]
use helpers::{HELPER_START_GRACE, settle_started};
pub use helpers::{
    cancel_helper, helper_output, may_run_as_caller, poll_caller_helpers, run_caller_helper,
    run_helper, wait_helper,
};
use helpers::{cancel_helpers, poll_helpers};

/// One pass: queue the self-improvement runs that are due, end what
/// ended, then start what may start. Returns the ids
/// started. A row that cannot be ended or started is logged and left for
/// the next tick; a start that fails before its job could launch ends the
/// row `failed`, and one that fails after leaves it to be recovered by key.
pub fn tick(store: &Store, config: &Config, jobs: &dyn JobRunner) -> Result<Vec<i64>, StoreError> {
    // Each role's self-improvement run, when one is due (section 4).
    store.queue_due_improve()?;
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
    // The chief's and the owner token's helpers, which no activation
    // polls: recorded as they end, so they count in the caller's figures.
    if let Err(error) = poll_caller_helpers(store, jobs) {
        eprintln!("yardd: helper jobs of the chief or the owner: {error}");
    }
    let mut started = Vec::new();
    for row in store.startable_activations()? {
        match start(store, config, jobs, &row) {
            Ok(()) => started.push(row.id),
            Err(error) => {
                eprintln!("yardd: starting activation A-{}: {error}", row.id);
                // Marked running, the job may have launched though the reply
                // was lost: the row stays running, and a later tick finds the
                // job by its key, or stops the key before it ends the row
                // (contracts.md, rule 11). Before that nothing launched.
                if store.activation(row.id)?.state == ActivationState::Queued {
                    let failed = Exit::Job { succeeded: false };
                    store.end_activation(row.id, failed, &Ended::default())?;
                }
            }
        }
    }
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
        (None, None) => (Ended::default(), None),
    };
    // A compaction that `restore` did not record, whatever else ended the
    // activation: the session ran on without its state put back. A `stopped`
    // one stays so: the owner's stop restarts nothing, and a stopped session
    // is never resumed (section 3, 10).
    let exit = match exit {
        Exit::Job { .. } | Exit::Timeout if unrestored(store, row.id, seen)? => Exit::Compacted,
        exit => exit,
    };
    // Its helper jobs end with it (harness.md section 1), before its row
    // does, so its delegated sums are whole when it ends.
    let why = match exit {
        Exit::Stopped => "stopped",
        Exit::Timeout => "timeout",
        Exit::Job { .. } => "its session exited",
        Exit::Compacted => "compacted",
        Exit::Interrupted => "a restart of yardd cut it off",
    };
    cancel_helpers(store, jobs, row.id, why)?;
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
    };
    Ok(((ended, seen), result.cut))
}

/// The brief `name` gets for `subject` from the store as it is now.
pub(crate) fn brief_of(
    store: &Store,
    config: &Config,
    name: &str,
    charter_path: &Path,
    subject: Subject,
) -> Result<crate::brief::Brief, String> {
    let role = config.role(name);
    let read = |path: &Path| {
        std::fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))
    };
    let charter = read(charter_path)?;
    // Read each brief, so an owner's edit is in the next one.
    let authority = config.authority.read()?;
    match subject.kind {
        // The self-improvement run has its own brief (section 4).
        SubjectKind::Improve => {
            let preamble = crate::briefs::improve_preamble(&config.jobs.briefs)?;
            crate::improve::build(store, name, &role, &preamble, &authority, &charter)
        }
        _ => {
            let preamble = crate::briefs::activation_preamble(&config.jobs.briefs)?;
            let triage = crate::brief::triage_for(store, config, name, subject)?;
            crate::brief::build(
                store, name, &role, subject, &preamble, &authority, &charter, &triage,
            )
            .map_err(|error| error.to_string())
        }
    }
}

/// [`brief_of`] for `row`'s activation: a stand-up activation ends on the
/// stand-up's text and ask (section 4), at a start and after a compaction.
fn activation_brief(
    store: &Store,
    config: &Config,
    row: &Activation,
    charter_path: &Path,
    subject: Subject,
) -> Result<crate::brief::Brief, String> {
    let mut brief = brief_of(store, config, &row.role, charter_path, subject)?;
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
    let brief = activation_brief(store, config, &row, charter_path, subject)?;
    let text = crate::brief::restore(store, &role, &brief, subject)
        .map_err(|error| error.to_string())?
        + &store
            .restore_tail(row.session_id)
            .map_err(|error| error.to_string())?;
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
    name: &str,
) -> Result<Verdict, String> {
    let serving = |model: Option<&str>| model.and_then(|model| config.harness_for(model));
    let next = serving(Some(name));
    let ttl = next.map_or(
        Duration::from_secs(crate::session_age::UNMEASURED_TTL_MINUTES * 60),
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
        },
        &crate::session_age::NextTurn {
            model: Some(name),
            harness: next.map(|(harness, _)| harness),
            now: store.now(),
            ttl,
            max_tokens: config.jobs.resume_max_tokens,
        },
    ))
}

/// The handoff a role session started fresh for its size is sent: `before`'s
/// final text whole, and the unsettled findings of its ticket's PR.
fn activation_handoff(store: &Store, before: &Activation) -> Result<String, String> {
    let final_text = before
        .log
        .as_deref()
        .and_then(|log| std::fs::read_to_string(log).ok())
        .unwrap_or_default();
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
    Ok(crate::session_age::handoff(
        Some((&label, &final_text)),
        &findings,
    ))
}

/// Build `row`'s brief, record it with the row running, and start its job.
fn start(
    store: &Store,
    config: &Config,
    jobs: &dyn JobRunner,
    row: &Activation,
) -> Result<(), String> {
    let role = config.role(&row.role);
    let charter_path = role
        .charter
        .as_ref()
        .ok_or_else(|| format!("[roles.{}] names no charter", row.role))?;
    let model = role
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
    // Before the brief reads the decisions: one recorded while it is built is
    // stamped after `seen_at`, so the activation is refused until it reads it.
    store.mark_seen(row.id).map_err(|error| error.to_string())?;
    let brief = activation_brief(store, config, row, charter_path, subject)?;
    // The fixed part between its two lines, as after every compaction.
    let text = brief.framed();
    let name = model.recorded();
    let key = row.job_key();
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
    // The restart of an `unsettled` activation follows that one, and
    // resumes its conversation once with a one-line prompt (section 3);
    // an `improve` run has no session, so it is found by `retry_of`.
    let unsettled = row
        .retry_of
        .map(|id| store.activation(id))
        .transpose()
        .map_err(|error| error.to_string())?
        .filter(|earlier| match earlier.end_reason {
            Some(EndReason::Unsettled) => true,
            // A timeout or first failed end whose session this restart does
            // not share (an `improve` run, a ticketless due or wake firing:
            // each is its own session) is found by `retry_of` too, and
            // resumed the same way; the rest go by their shared session.
            Some(EndReason::Timeout) => earlier.session_id != row.session_id,
            Some(EndReason::Failed) => {
                earlier.retry_of.is_none()
                    && !earlier.resumed
                    && earlier.session_id != row.session_id
            }
            _ => false,
        });
    let before = match unsettled.clone() {
        Some(earlier) => Some(earlier),
        None => store
            .session_before(row)
            .map_err(|error| error.to_string())?,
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
            &name,
        )?),
        (Some(before), Some(aged), None) => Some(session_age(
            store,
            config,
            Some(aged),
            None,
            before.model.as_deref(),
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
    let resume = before.as_ref().filter(|_| !past_half).and_then(|before| {
        let session = match (&unsettled, &session) {
            (Some(_), _) if earlier_reset => return None,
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
            if subject.kind == SubjectKind::Topic
                && session.job.is_none()
                && session.reset_at.is_none() =>
        {
            improve_to_adopt(store, config, jobs, &role, standup, &row.role, model)?
        }
        _ => None,
    };
    // A session the rule starts fresh for its size is sent its own final
    // text whole and the PR's unsettled findings, not the cut final text
    // alone of the returning-subject block.
    let text = match (&before, age) {
        (Some(before), Some(Verdict::Handoff)) => {
            let handoff = activation_handoff(store, before)?;
            match handoff.is_empty() {
                true => text,
                false => format!("{}\n\n{handoff}", text.trim_end()),
            }
        }
        _ => text,
    };
    let token = crate::service::actor::generate(Kind::Role)
        .map_err(|_| "no random bytes for a token".to_string())?;
    let applied = brief
        .lessons_always
        .iter()
        .chain(&brief.lessons_applied)
        .copied()
        .collect();
    store
        .mark_running(
            row.id,
            &Started {
                key: key.clone(),
                model: Some(name.clone()),
                family: Some(model.family.clone()),
                brief_bytes: text.len(),
                stable_bytes: brief.stable_bytes,
                stable_hash: brief.stable_hash(),
                lessons_applied: applied,
                lessons_left_out: brief.lessons_left_out.clone(),
                resumes: before
                    .as_ref()
                    .map(|before| before.id)
                    .or(adopt.as_ref().map(|(run, _)| run.id)),
            },
        )
        .map_err(|error| error.to_string())?;
    // Valid while the activation runs; the supervisor's limit bounds it.
    let expires = store
        .now()
        .plus(Duration::from_secs((role.activation_max_minutes + 1) * 60));
    store
        .issue_activation_token(
            row.id,
            &row.role,
            &crate::service::actor::hash(&token),
            expires,
        )
        .map_err(|error| error.to_string())?;
    let worktree = activation_dir(charter_path, &row.role, &config.jobs.state);
    std::fs::create_dir_all(&worktree)
        .map_err(|error| format!("{}: {error}", worktree.display()))?;
    hook_settings(&worktree, role.compaction_hooks)?;
    let spec = JobSpec {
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
        brief: text,
        // An activation's brief is not a ticket's text: nothing to pin.
        revision: 0,
        findings: Vec::new(),
        authors: Vec::new(),
        builder: None,
        tier: Tier::Normal,
        repair: None,
        conflict: None,
        merge_review: None,
        docs: String::new(),
        lane: Default::default(),
        token_limit: None,
        // The activation's own token travels in `ActivationJob`; it is not a
        // lane's.
        token: None,
        activation: Some(ActivationJob {
            id: row.id,
            model: name,
            // The engine stops it at `activation_max_minutes`; the
            // supervisor's limit, a minute later, holds while yardd is down.
            timeout_ms: (role.activation_max_minutes + 1) * 60_000,
            token,
            compact_window_tokens: role.compact_window_tokens,
            permission_wait_secs: Some(config.owner.permission_wait_secs),
        }),
        slot: None,
        build_only: false,
        failed_first: Vec::new(),
    };
    // A resume that fails starts fresh, from the full brief.
    let held_event = session.as_ref().and_then(|held| held.shown_event);
    let adopted = adopt
        .as_ref()
        .map(|(run, _)| run.stable_hash.clone().unwrap_or_default());
    let attempt = match resume {
        Some((before, session, from)) => {
            // Set when the session gets only the one line: it saw nothing new.
            let mut one_line = session.is_none().then(|| before.clone());
            let (prompt, listed) = match session {
                None => (
                    match stopped.as_deref() {
                        Some(reason) => crate::brief::stopped_prompt(subject, row.ticket, reason),
                        None => crate::brief::unsettled_prompt(subject, row.ticket),
                    },
                    held_event,
                ),
                Some(session) => {
                    // A session from before the cursor was kept has read
                    // the store up to its last start.
                    let shown_seq = match session.shown_seq {
                        Some(seq) => seq,
                        None => store
                            .write_seq_at(before.started_at.unwrap_or(before.queued_at))
                            .map_err(|error| error.to_string())?,
                    };
                    let last = crate::brief::Resuming {
                        id: before.id,
                        end_reason: crate::cli::word(&before.end_reason).unwrap_or_default(),
                        ended_at: before.ended_at.unwrap_or(before.queued_at),
                        session: session.id,
                        shown_seq,
                        shown_event: session.shown_event,
                        fixed_hash: session.fixed_hash.clone().or(before.stable_hash.clone()),
                    };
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
                                .written_after(last.shown_seq)
                                .map_err(|error| error.to_string())?
                                .is_empty());
                    match line {
                        Some(line) if !unseen => {
                            one_line = Some(before.clone());
                            (line, held_event)
                        }
                        line => {
                            let (prompt, listed) = crate::brief::resume_prompt_shown(
                                store, &row.role, &role, &brief, subject, &last,
                            )
                            .map_err(|error| error.to_string())?;
                            match line {
                                Some(line) => (format!("{line}\n\n{prompt}"), listed),
                                None => (prompt, listed),
                            }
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
            ))
        }
        // The adopt prompt lists no events: the cursor stays where it was.
        None => adopt.map(|(run, from)| {
            let prompt = crate::standup::adopt_prompt(run.id, &brief);
            (
                run.id,
                from,
                prompt,
                session.as_ref().and_then(|s| s.shown_event),
                None,
            )
        }),
    };
    let resumed = attempt.and_then(|(from_id, from, prompt, event, one_line)| {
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
        match jobs.resume(&key, &from, &spec, &prompt) {
            Ok(handle) => Some((handle, prompt, event, one_line)),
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
    let (handle, shown, shown_event, one_line) = match resumed {
        Some((handle, prompt, event, one_line)) => {
            store
                .set_activation_resumed(row.id)
                .map_err(|error| error.to_string())?;
            (handle, crate::brief::shown_posts(&prompt), event, one_line)
        }
        None => (
            jobs.start(&key, &spec).map_err(|error| error.to_string())?,
            brief.posts.clone(),
            brief.shown_event,
            None,
        ),
    };
    store
        .set_activation_handle(row.id, &handle.0)
        .map_err(|error| error.to_string())?;
    // The job is launched: this is a restart of what a failed-activation
    // alert was about.
    store
        .activation_restarted(row.id)
        .map_err(|error| error.to_string())?;
    // Every prompt stores the point it read the store at, the fixed part
    // the session now holds and the conversation it went to.
    if let Some(session) = &session {
        // A one-line resume showed neither the new writes nor the brief's
        // fixed part: the cursor and hash stay where the session last
        // held them, so the next boundary carries what came since.
        let (seq, hash) = match &one_line {
            Some(before) => (
                match session.shown_seq {
                    Some(seq) => seq,
                    None => store
                        .write_seq_at(before.started_at.unwrap_or(before.queued_at))
                        .map_err(|error| error.to_string())?,
                },
                session
                    .fixed_hash
                    .clone()
                    .or(before.stable_hash.clone())
                    .unwrap_or_default(),
            ),
            None => (shown_seq, fixed_hash),
        };
        store
            .record_prompt(session.id, seq, shown_event, &hash, &handle.0)
            .map_err(|error| error.to_string())?;
    }
    // The role has the posts its brief or prompt shows once its job runs.
    store
        .pick_up(&row.role, &shown)
        .map_err(|error| error.to_string())
}

/// How long the prompt cache of the harness serving `model` keeps a
/// session after its last turn: the driver's own, half an hour when no
/// harness serves the model (section 4).
fn cache_ttl(config: &Config, model: &str) -> Duration {
    let secs = config
        .harness_for(model)
        .and_then(|(name, _)| harness::Driver::named(name))
        .map_or(30 * 60, harness::Driver::cache_ttl_secs);
    Duration::from_secs(secs)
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
    let ttl = cache_ttl(config, &model.model);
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

/// The tests not yet moved to `activations/tests/` (t-1137 moves them),
/// on the shared harness there.
#[cfg(test)]
mod inline_tests {
    use std::time::Duration;

    use serde_json::json;

    use super::*;
    use crate::ports::job_runner::JobOutput;
    use crate::ports::job_runner::Usage;
    use crate::store::testing::ticket;
    use crate::store::{
        ActivationState, EndReason, LessonKind, NewLesson, NewPost, PostFilter, PostKind,
    };

    use super::tests::{DAY, Harness, ROLE, build, harness, section};

    /// console-api.md Amendment 15: the five alerts a role acts on.
    mod role_alerts {
        use super::*;
        use crate::store::Post;
        use crate::store::alerts::{AlertKind, Raise};
        use crate::store::cards::Card;

        /// [`harness`] with `[alerts]` set by `lines`.
        fn routed(lines: &str) -> Harness {
            harness(&format!("[alerts]\n{lines}\n"))
        }

        /// The alerts `yardd` wrote to `to`.
        fn to(h: &Harness, to: &str) -> Vec<Post> {
            let filter = PostFilter {
                addressee: to,
                after: 0,
                kind: Some(PostKind::Alert),
                open_questions: false,
            };
            h.store
                .read_posts(&filter)
                .unwrap()
                .into_iter()
                .filter(|post| post.sender == "yardd" && post.addressee == to)
                .collect()
        }

        fn card(first: &str) -> Card {
            Card {
                first: first.to_string(),
                means: "One ticket waits.".to_string(),
                act: vec!["Nothing is needed from you: switchyard has it.".to_string()],
                controls: Vec::new(),
                evidence: vec!["Since 10:00".to_string()],
                detail: None,
                key: None,
            }
        }

        fn raise(h: &Harness, kind: AlertKind, key: &str, ticket: Option<TicketId>) -> Post {
            h.store
                .raise_alert(Raise {
                    kind,
                    key: key.to_string(),
                    card: card("Box has been unreachable since 10:00"),
                    ticket,
                    subject: None,
                    away: None,
                })
                .unwrap()
                .expect("an alert")
        }

        fn reply(h: &Harness, sender: &str, root: i64) -> Post {
            let id = h.post(sender, "", PostKind::Post, Some(root));
            h.store.post(id).unwrap()
        }

        fn closing(h: &Harness, root: i64) -> Option<String> {
            let topic = h.store.topic(root).unwrap();
            (!topic.open).then(|| topic.replies.last().unwrap().body.clone())
        }

        #[test]
        fn github_not_answering_goes_to_switchyard_without_the_owners_lines() {
            let h = harness("");
            h.store.waiter_opened("switchyard", None).unwrap();
            let t = ticket(&h.store, "a", &[]).id;
            h.store.condition_hold("github:r", t).unwrap();
            assert!(
                h.store
                    .condition_alert("github:r", 0, Some("down"))
                    .unwrap()
            );
            let [alert] = to(&h, "switchyard").try_into().unwrap();
            assert!(
                alert.body.starts_with("GitHub has not answered for r for "),
                "{}",
                alert.body
            );
            assert!(!alert.body.contains("Nothing is needed"), "{}", alert.body);
            assert!(to(&h, "owner").is_empty());
        }

        #[test]
        fn a_check_queued_too_long_goes_to_switchyard_without_the_owners_lines() {
            let h = harness("");
            h.store.waiter_opened("switchyard", None).unwrap();
            let t = ticket(&h.store, "a", &[]).id;
            h.store.condition_hold("ci-queued:r", t).unwrap();
            assert!(
                h.store
                    .condition_alert("ci-queued:r", 0, Some("queued"))
                    .unwrap()
            );
            let [alert] = to(&h, "switchyard").try_into().unwrap();
            assert!(
                alert
                    .body
                    .starts_with(&format!("{t}: CI has been queued for ")),
                "{}",
                alert.body
            );
            assert!(!alert.body.contains("Nothing is needed"), "{}", alert.body);
            assert!(to(&h, "owner").is_empty());
            // The queued check clearing closes the role's topic with the
            // clearing line.
            assert!(h.store.condition_release("ci-queued:r", t).unwrap());
            assert_eq!(
                closing(&h, alert.id).as_deref(),
                Some("Yard is no longer waiting on the queued CI for r")
            );
        }

        #[test]
        fn a_token_cap_goes_to_the_role_that_paces_the_work() {
            let h = harness("max_tokens_per_day = 100\n[alerts]\ntoken_cap = \"switchyard\"");
            h.store.waiter_opened("switchyard", None).unwrap();
            h.jobs.use_tokens(Some(100));
            h.post("surveyor", ROLE, PostKind::Post, None);
            let [first] = h.tick().try_into().unwrap();
            h.store.stop_activation(first).unwrap();
            h.tick();
            h.post("surveyor", ROLE, PostKind::Post, None);
            assert!(h.tick().is_empty());
            let [alert] = to(&h, "switchyard").try_into().unwrap();
            assert!(
                alert
                    .body
                    .starts_with("Flywheel has used its tokens for today"),
                "{}",
                alert.body
            );
            assert!(to(&h, "owner").is_empty());
            // The day turning ends it.
            h.clock.advance(DAY);
            h.store.close_token_caps().unwrap();
            assert!(closing(&h, alert.id).is_some());
        }

        #[test]
        fn an_activation_failing_twice_goes_to_switchyard() {
            let h = harness("");
            h.store.waiter_opened("switchyard", None).unwrap();
            h.post("surveyor", ROLE, PostKind::Post, None);
            h.tick();
            h.tick();
            assert!(h.tick().is_empty());
            let [alert] = to(&h, "switchyard").try_into().unwrap();
            assert!(
                alert.body.starts_with("Flywheel failed twice on "),
                "{}",
                alert.body
            );
            assert!(to(&h, "owner").is_empty());
        }

        #[test]
        fn the_roles_own_token_cap_goes_to_the_owner_at_once_saying_so() {
            let h = harness("max_tokens_per_day = 100");
            h.jobs.use_tokens(Some(100));
            h.post("surveyor", ROLE, PostKind::Post, None);
            let [first] = h.tick().try_into().unwrap();
            h.store.stop_activation(first).unwrap();
            h.tick();
            h.post("surveyor", ROLE, PostKind::Post, None);
            assert!(h.tick().is_empty());
            let [card] = to(&h, "owner").try_into().unwrap();
            assert!(
                card.body
                    .contains("This is about flywheel, which would have had it."),
                "{}",
                card.body
            );
            assert!(to(&h, ROLE).is_empty());
        }

        #[test]
        fn a_role_with_activations_and_no_token_cap_is_not_there() {
            let h = build("[alerts]\ngithub_repo = \"flywheel\"");
            let card = raise(&h, AlertKind::GithubRepo, "github:r", None);
            assert_eq!(card.addressee, "owner");
            assert!(
                card.body
                    .contains("Flywheel would have had this and is not running."),
                "{}",
                card.body
            );
            assert!(h.rows().is_empty());
        }

        #[test]
        fn a_running_role_gets_its_alert_as_a_root_and_one_activation() {
            let h = routed("host = \"flywheel\"");
            let alert = raise(&h, AlertKind::Host, "host box", None);
            assert_eq!(alert.addressee, ROLE);
            assert!(to(&h, "owner").is_empty());
            // `yardd` reads nothing, so is never subscribed.
            assert_eq!(h.store.subscribers(alert.id).unwrap(), ["flywheel"]);
            let [row] = h.rows().try_into().unwrap();
            assert_eq!(row.subject, format!("post:{}", alert.id));
            // The role's reply is accepted, and to yardd.
            let answer = reply(&h, ROLE, alert.id);
            assert_eq!(answer.reply_to, Some(alert.id));
            assert_eq!(h.rows().len(), 1);
        }

        #[test]
        fn a_role_the_job_runner_cannot_start_is_not_there() {
            let h = routed("host = \"flywheel\"");
            h.store.set_runner_up(false);
            let card = raise(&h, AlertKind::Host, "host box", None);
            assert_eq!(card.addressee, "owner");
            assert!(
                card.body
                    .contains("Flywheel would have had this and is not running."),
                "{}",
                card.body
            );
            assert!(h.rows().is_empty());
            // A connected waiter still reaches it.
            h.store.waiter_opened(ROLE, None).unwrap();
            let alert = raise(&h, AlertKind::Host, "host other", None);
            assert_eq!(alert.addressee, ROLE);
        }

        #[test]
        fn a_role_whose_activations_failed_twice_and_were_not_restarted_is_not_there() {
            let h = harness("[alerts]\nhost = \"flywheel\"\n");
            h.store.waiter_opened("switchyard", None).unwrap();
            let root = h.post("surveyor", ROLE, PostKind::Post, None);
            h.tick();
            h.tick();
            assert!(h.tick().is_empty());
            let [failed] = to(&h, "switchyard").try_into().unwrap();
            assert!(failed.body.starts_with("Flywheel failed twice on "));
            // Its budget is whole, yet it cannot start: the owner has it.
            let card = raise(&h, AlertKind::Host, "host box", None);
            assert_eq!(card.addressee, "owner");
            assert!(
                card.body
                    .contains("Flywheel would have had this and is not running."),
                "{}",
                card.body
            );
            // Closing the failed alert is not a restart: the owner still has it.
            h.store
                .resolve_topic(failed.id, "switchyard", Some("Fixed the charter"))
                .unwrap();
            let card = raise(&h, AlertKind::Host, "host other", None);
            assert_eq!(card.addressee, "owner");
            // Once the activation starts again on the subject, it can start.
            h.post("owner", "", PostKind::Post, Some(root));
            h.jobs.hold(true);
            assert_eq!(h.tick().len(), 1);
            let alert = raise(&h, AlertKind::Host, "host third", None);
            assert_eq!(alert.addressee, ROLE);
        }

        #[test]
        fn a_start_that_launched_nothing_leaves_the_failed_alert_and_the_block_in_place() {
            let h = harness("[alerts]\nhost = \"flywheel\"\n");
            h.store.waiter_opened("switchyard", None).unwrap();
            let root = h.post("surveyor", ROLE, PostKind::Post, None);
            h.tick();
            h.tick();
            assert!(h.tick().is_empty());
            let [failed] = to(&h, "switchyard").try_into().unwrap();
            h.store
                .resolve_topic(failed.id, "switchyard", Some("Fixed the charter"))
                .unwrap();
            // The activation starts again, but its job never launches.
            h.post("owner", "", PostKind::Post, Some(root));
            h.jobs.fail_next_start(false);
            assert!(h.tick().is_empty());
            let card = raise(&h, AlertKind::Host, "host box", None);
            assert_eq!(card.addressee, "owner", "{}", card.body);
            // A start that launches is the restart.
            h.jobs.hold(true);
            assert_eq!(h.tick().len(), 1);
            let alert = raise(&h, AlertKind::Host, "host other", None);
            assert_eq!(alert.addressee, ROLE);
        }

        #[test]
        fn an_alert_to_a_role_that_wakes_on_alerts_starts_one_activation() {
            let h = harness("wake_on = [\"post:alert\"]\n[alerts]\nhost = \"flywheel\"\n");
            let alert = raise(&h, AlertKind::Host, "host box", None);
            assert_eq!(alert.addressee, ROLE);
            let [row] = h.rows().try_into().unwrap();
            assert_eq!(row.subject, format!("post:{}", alert.id));
        }

        /// D-1075-1, 4: a role woken by `post:alert` for an alert sent to
        /// another role raises no failure alert when its activation fails.
        #[test]
        fn a_wake_on_alert_activation_that_ends_failed_twice_posts_nothing() {
            let h = harness("wake_on = [\"post:alert\"]");
            for _ in 0..2 {
                h.jobs
                    .script(JobKind::Activation, JobState::Failed, JobOutput::None);
            }
            // An alert to everyone reaches the role as a wake match.
            let alert = h.post("yardd", "all", PostKind::Alert, None);
            let [row] = h.rows().try_into().unwrap();
            assert_eq!(row.subject, format!("due:P-{alert}"));
            h.tick();
            h.tick();
            h.tick();
            assert_eq!(h.rows().len(), 2);
            assert!(
                h.store
                    .open_alert_keys(AlertKind::ActivationFailed)
                    .unwrap()
                    .is_empty()
            );
        }

        #[test]
        fn a_start_on_the_topic_ends_the_failed_alert_written_for_its_root_post() {
            let h = harness("[alerts]\nactivation_failed = \"switchyard\"\n");
            h.store.waiter_opened("switchyard", None).unwrap();
            let root = h.post("owner", ROLE, PostKind::Post, None);
            h.jobs
                .script(JobKind::Activation, JobState::Failed, JobOutput::None);
            let [first] = h.tick().try_into().unwrap();
            let [second] = h.tick().try_into().unwrap();
            assert!(h.tick().is_empty());
            assert_eq!(h.row(first).subject, format!("post:{root}"));
            assert_eq!(h.row(second).subject, format!("post:{root}"));
            let [failed] = to(&h, "switchyard").try_into().unwrap();
            assert!(failed.body.starts_with("Flywheel failed twice on "));
            // The owner's reply starts the role on the same subject, written
            // as the topic: a topic and its root post are one.
            h.post(ROLE, "", PostKind::Post, Some(root));
            h.post("owner", "", PostKind::Post, Some(root));
            h.jobs.hold(true);
            let [third] = h.tick().try_into().unwrap();
            assert_eq!(h.row(third).subject, format!("topic:{root}"));
            assert!(closing(&h, failed.id).is_some());
        }

        #[test]
        fn a_reply_after_the_sweep_read_its_list_restarts_the_time() {
            let h = routed("host = \"flywheel\"");
            let alert = raise(&h, AlertKind::Host, "host box", None);
            let id = h.store.alert_of_post(alert.id).unwrap().unwrap().id;
            h.clock.advance(Duration::from_secs(61 * 60));
            // The alert was due when the sweep listed it; the role's reply
            // committed before the sweep took the write lock.
            reply(&h, ROLE, alert.id);
            assert!(h.store.quiet_card(id, 60).unwrap().is_none());
            assert!(to(&h, "owner").is_empty());
            h.clock.advance(Duration::from_secs(61 * 60));
            let card = h.store.quiet_card(id, 60).unwrap().expect("due again");
            assert!(
                card.body
                    .contains("Flywheel has had this for 2 hours and last answered 1 hour ago."),
                "{}",
                card.body
            );
        }

        #[test]
        fn a_role_hands_its_alert_on_and_the_owners_reply_reaches_it() {
            let h = harness("");
            h.store.waiter_opened("switchyard", None).unwrap();
            let alert = raise(&h, AlertKind::Host, "host box", None);
            assert_eq!(alert.addressee, "switchyard");
            // Any role may hand it on; flywheel does.
            let card = h
                .store
                .hand_alert(alert.id, ROLE, "the box needs hands")
                .unwrap();
            assert_eq!(card.addressee, "owner");
            assert!(
                card.body
                    .starts_with("Box has been unreachable since 10:00"),
                "{}",
                card.body
            );
            assert!(
                card.body
                    .contains("Flywheel: the box needs hands\n\nOne ticket waits."),
                "{}",
                card.body
            );
            assert!(
                h.store
                    .subscribers(card.id)
                    .unwrap()
                    .contains(&ROLE.to_string())
            );
            let answer = reply(&h, "owner", card.id);
            assert_eq!(
                (answer.addressee.as_str(), &answer.tags[..]),
                ("all", &[ROLE.to_string()][..])
            );
            // The owner has it: a second hand-on is refused.
            let again = h
                .store
                .hand_alert(alert.id, "switchyard", "still down")
                .unwrap_err();
            assert!(again.to_string().contains("already has"), "{again}");
            // Not on any other post.
            let note = h.post("surveyor", "switchyard", PostKind::Post, None);
            let other = h.store.hand_alert(note, "switchyard", "x").unwrap_err();
            assert!(other.to_string().contains("not an alert"), "{other}");
        }

        #[test]
        fn a_hand_on_is_refused_once_the_cause_has_ended() {
            let h = harness("");
            h.store.waiter_opened("switchyard", None).unwrap();
            let alert = raise(&h, AlertKind::Host, "host box", None);
            assert_eq!(
                h.store
                    .end_alerts("host box", "Box is reachable again")
                    .unwrap(),
                1
            );
            let refused = h.store.hand_alert(alert.id, "switchyard", "x").unwrap_err();
            assert!(refused.to_string().contains("has ended"), "{refused}");
            assert!(to(&h, "owner").is_empty());
        }

        #[test]
        fn the_owners_reply_on_a_card_about_a_parked_ticket_goes_to_the_parks_taker() {
            let h = harness("");
            let t = ticket(&h.store, "a", &[]).id;
            h.park(t);
            let taker = h.store.open_park(t).unwrap().expect("a park").addressee;
            let card = raise(&h, AlertKind::ActivationFailed, "failed", Some(t));
            assert_eq!(card.addressee, "owner");
            // Neither the alert's role nor the reader with no park.
            assert!(
                !["switchyard", "surveyor"].contains(&taker.as_str()),
                "{taker}"
            );
            assert_eq!(reply(&h, "owner", card.id).tags, [taker]);
        }

        #[test]
        fn a_quiet_role_sends_the_owner_the_card_once_after_the_time() {
            let h = routed("host = \"flywheel\"\nowner_after_minutes = 60");
            let alert = raise(&h, AlertKind::Host, "host box", None);
            h.clock.advance(Duration::from_secs(30 * 60));
            reply(&h, ROLE, alert.id);
            // An hour from the alert, half an hour from the reply.
            h.clock.advance(Duration::from_secs(31 * 60));
            assert!(h.store.alert_owner_quiet(60).unwrap().is_empty());
            h.clock.advance(Duration::from_secs(30 * 60));
            let [card] = h.store.alert_owner_quiet(60).unwrap().try_into().unwrap();
            assert!(
                card.body
                    .contains("Flywheel has had this for 1 hour and last answered 1 hour ago."),
                "{}",
                card.body
            );
            h.clock.advance(Duration::from_secs(2 * 60 * 60));
            assert!(h.store.alert_owner_quiet(60).unwrap().is_empty());
            assert_eq!(to(&h, "owner").len(), 1);
        }

        #[test]
        fn a_role_that_never_answers_sends_it_on_and_an_ended_cause_does_not() {
            let h = routed("host = \"flywheel\"\ngithub_repo = \"flywheel\"");
            raise(&h, AlertKind::Host, "host box", None);
            raise(&h, AlertKind::GithubRepo, "github:r", None);
            h.store
                .end_alerts("github:r", "GitHub answers again")
                .unwrap();
            h.clock.advance(Duration::from_secs(60 * 60));
            let [card] = h.store.alert_owner_quiet(60).unwrap().try_into().unwrap();
            assert!(
                card.body
                    .contains("Flywheel has had this for 1 hour and has not answered."),
                "{}",
                card.body
            );
        }

        #[test]
        fn the_cause_ending_closes_the_roles_topic_and_the_owners_card() {
            let h = harness("");
            h.store.waiter_opened("switchyard", None).unwrap();
            let alert = raise(&h, AlertKind::Host, "host box", None);
            let card = h
                .store
                .hand_alert(alert.id, "switchyard", "needs hands")
                .unwrap();
            h.store
                .end_alerts("host box", "Box is reachable again")
                .unwrap();
            for root in [alert.id, card.id] {
                assert_eq!(closing(&h, root).as_deref(), Some("Box is reachable again"));
            }
        }

        #[test]
        fn closing_a_failed_activation_alert_closes_the_owners_card() {
            let h = harness("");
            h.store.waiter_opened("switchyard", None).unwrap();
            let alert = raise(&h, AlertKind::ActivationFailed, "failed", None);
            let card = h.store.hand_alert(alert.id, "switchyard", "look").unwrap();
            h.store
                .resolve_topic(alert.id, "switchyard", Some("Restarted it"))
                .unwrap();
            assert_eq!(closing(&h, card.id).as_deref(), Some("Restarted it"));
            // Its time limit ends with it.
            h.clock.advance(DAY);
            assert!(h.store.alert_owner_quiet(60).unwrap().is_empty());
        }

        #[test]
        fn a_roles_close_is_refused_while_yardd_sees_the_cause_open() {
            let h = harness("max_tokens_per_day = 100\n[alerts]\ntoken_cap = \"switchyard\"");
            h.store.waiter_opened("switchyard", None).unwrap();
            let host = raise(&h, AlertKind::Host, "host box", None);
            let cap = raise(&h, AlertKind::TokenCap, "token-cap flywheel 0", None);
            let t = ticket(&h.store, "a", &[]).id;
            h.store.condition_hold("main:r", t).unwrap();
            h.store.condition_alert("main:r", 0, None).unwrap();
            assert!(
                h.store
                    .condition_alert("main:r", 0, Some("Failed: ci."))
                    .unwrap()
            );
            let [main] = to(&h, ROLE).try_into().unwrap();
            for (root, by) in [
                (host.id, "switchyard"),
                (cap.id, "switchyard"),
                (main.id, ROLE),
            ] {
                let refused = h.store.resolve_topic(root, by, None).unwrap_err();
                assert!(refused.to_string().contains("still open"), "{refused}");
            }
            // yardd may.
            h.store.resolve_topic(host.id, "yardd", None).unwrap();
            // A red main is a root its role replies on, and closes with the
            // clearing line.
            assert_eq!(reply(&h, ROLE, main.id).reply_to, Some(main.id));
            assert!(h.store.condition_release("main:r", t).unwrap());
            assert!(closing(&h, main.id).is_some());
        }

        #[test]
        fn a_roles_close_is_accepted_on_a_failed_activation_or_tools_alert() {
            let h = harness("");
            h.store.waiter_opened("switchyard", None).unwrap();
            let failed = raise(&h, AlertKind::ActivationFailed, "failed", None);
            h.store
                .resolve_topic(failed.id, "switchyard", None)
                .unwrap();
            let tools = h
                .store
                .new_post(&NewPost {
                    sender: "yardd".to_string(),
                    addressee: Some("switchyard".to_string()),
                    kind: PostKind::Alert,
                    ticket: None,
                    reply_to: None,
                    body: "tools_failed on box".to_string(),
                })
                .unwrap();
            h.store.resolve_topic(tools.id, "switchyard", None).unwrap();
        }

        #[test]
        fn the_owner_closing_the_card_makes_no_new_one_and_the_end_writes_nothing_on_it() {
            let h = harness("");
            h.store.waiter_opened("switchyard", None).unwrap();
            let alert = raise(&h, AlertKind::Host, "host box", None);
            let owners = h
                .store
                .hand_alert(alert.id, "switchyard", "needs hands")
                .unwrap();
            h.store
                .resolve_topic(owners.id, "yardd", Some("Seen"))
                .unwrap();
            assert!(h.store.topic(alert.id).unwrap().open);
            h.clock.advance(DAY);
            assert!(h.store.alert_owner_quiet(60).unwrap().is_empty());
            let again = h.store.raise_alert(Raise {
                kind: AlertKind::Host,
                key: "host box".to_string(),
                card: card("Box has been unreachable since 10:00"),
                ticket: None,
                subject: None,
                away: None,
            });
            assert!(again.unwrap().is_none());
            let replies = h.store.topic(owners.id).unwrap().replies.len();
            h.store
                .end_alerts("host box", "Box is reachable again")
                .unwrap();
            assert_eq!(h.store.topic(owners.id).unwrap().replies.len(), replies);
            assert_eq!(
                closing(&h, alert.id).as_deref(),
                Some("Box is reachable again")
            );
            assert_eq!(to(&h, "owner").len(), 1);
        }

        /// D-1075-1, 4: an activation whose subject is an alert never
        /// raises a failure alert of its own.
        #[test]
        fn an_alert_activation_that_ends_failed_twice_posts_nothing() {
            let h = harness("wake_on = [\"post:alert\"]\n[alerts]\nhost = \"flywheel\"\n");
            h.store.waiter_opened("switchyard", None).unwrap();
            for _ in 0..2 {
                h.jobs
                    .script(JobKind::Activation, JobState::Failed, JobOutput::None);
            }
            raise(&h, AlertKind::Host, "host box", None);
            let [first] = h.tick().try_into().unwrap();
            let [second] = h.tick().try_into().unwrap();
            assert!(h.tick().is_empty());
            assert_eq!(h.row(first).end_reason, Some(EndReason::Failed));
            assert_eq!(h.row(second).end_reason, Some(EndReason::Failed));
            assert!(to(&h, "switchyard").is_empty());
            assert!(to(&h, "owner").is_empty());
            assert!(
                h.store
                    .open_alert_keys(AlertKind::ActivationFailed)
                    .unwrap()
                    .is_empty()
            );
            assert!(h.tick().is_empty());
            assert_eq!(h.rows().len(), 2);
        }
    }

    #[test]
    fn each_activation_gets_its_session_by_the_table_and_a_ticketless_fire_one_of_its_own() {
        let h = harness("");
        let t1 = ticket(&h.store, "one", &[]).id;
        let a = h.settled_park(t1);
        let b = h.settled_park(t1);
        let root = h.post("surveyor", ROLE, PostKind::Post, None);
        let [c] = h.tick().try_into().unwrap();
        h.post(ROLE, "", PostKind::Post, Some(root));
        h.tick();
        let (a, b, c) = (h.row(a), h.row(b), h.row(c));
        assert!(a.session_id.is_some());
        assert_eq!(a.session_id, b.session_id);
        assert_ne!(a.session_id, c.session_id);
        let session = h.store.role_session(a.session_id.unwrap()).unwrap();
        assert_eq!(
            (session.kind.as_str(), session.key.clone()),
            ("ticket", format!("ticket:{}", t1.0))
        );
        let topic = h.store.role_session(c.session_id.unwrap()).unwrap();
        assert_eq!(topic.key, format!("topic:{root}"));
        // A fire with no ticket: one session per firing.
        h.store
            .add_repeating_commitment(ROLE, "every:1h", "look at the queue", 30, Some(1))
            .unwrap();
        let mut fires = Vec::new();
        for _ in 0..2 {
            h.clock.advance(Duration::from_secs(3_600));
            h.store.fire_due().unwrap();
            let [id] = h.tick().try_into().unwrap();
            h.tick();
            fires.push(h.row(id).session_id.unwrap());
        }
        assert_ne!(fires[0], fires[1]);
        for fire in fires {
            assert_eq!(h.store.role_session(fire).unwrap().kind, "due");
        }
    }

    #[test]
    fn a_decision_by_another_session_on_a_joined_ticket_is_the_first_headline() {
        let mut h = harness("");
        h.jobs.resumable();
        let t2 = ticket(&h.store, "two", &[]).id;
        let t1 = ticket(&h.store, "one", &[t2]).id;
        let t3 = ticket(&h.store, "three", &[]).id;
        h.settled_park(t1);
        h.jobs.hold(true);
        h.park(t2);
        h.park(t3);
        let [a2, a3] = h.tick().try_into().unwrap();
        h.writing(Some(a2));
        let joined = h.decide(t2, "Read at: none.\nThe shared crate stays.");
        h.clock.advance(Duration::from_secs(60));
        // Newer, but in the repo only: it comes after.
        h.writing(Some(a3));
        let other = h.decide(t3, "Read at: none.\nOne more round.");
        h.writing(None);
        h.end_all(&[t2, t3]);
        let prompt = h.resumed_park(t1);
        let headlines = section(&prompt, crate::brief::HEADLINES);
        let lines: Vec<&str> = headlines
            .lines()
            .filter(|line| line.starts_with("- "))
            .collect();
        assert!(
            lines[0].starts_with(&format!("- decision P-{joined} on {t2}")),
            "{headlines}"
        );
        assert!(lines[1].contains(&format!("P-{other}")), "{headlines}");
    }

    #[test]
    fn posts_to_the_role_stay_whole_when_the_lines_overflow_the_subject_budget() {
        let min = crate::config::MIN_PART_BYTES;
        let h = harness(&format!("subject_max_bytes = {min}"));
        h.jobs.resumable();
        let root = h.post("surveyor", ROLE, PostKind::Post, None);
        h.jobs.hold(true);
        let [first] = h.tick().try_into().unwrap();
        h.post(ROLE, "", PostKind::Post, Some(root));
        h.jobs.hold(false);
        h.tick();
        assert_eq!(h.row(first).end_reason, Some(EndReason::Waiting));
        h.clock.advance(Duration::from_secs(60));
        let reply = |sender: &str, body: String, tags: &[String]| {
            let new = NewPost {
                sender: sender.to_string(),
                addressee: None,
                kind: PostKind::Post,
                ticket: None,
                reply_to: Some(root),
                body,
            };
            h.store
                .new_post_with(&new, tags, (None, None), None)
                .unwrap()
        };
        reply("surveyor", "tag".to_string(), &["switchyard".to_string()]);
        let mut tagged = Vec::new();
        for n in 0..12 {
            for m in 0..4 {
                let sender = if m % 2 == 0 { "surveyor" } else { "switchyard" };
                reply(
                    sender,
                    format!("between us {n} {m}\n{}", "y".repeat(100)),
                    &[],
                );
            }
            tagged.push(reply(
                "switchyard",
                format!("flywheel: question {n}\n{}", "q".repeat(150)),
                &[ROLE.to_string()],
            ));
        }
        h.jobs.hold(true);
        h.tick();
        let [(_, prompt)] = h.jobs.resumed().try_into().unwrap();
        let new = section(&prompt, "What is new");
        for post in &tagged {
            assert!(
                new.contains(&format!("### P-{} post from switchyard", post.id)),
                "{new}"
            );
        }
        assert!(new.contains(&"q".repeat(150)), "{new}");
        assert!(new.contains("new posts left out"), "{new}");
    }

    #[test]
    fn twenty_replies_to_all_are_twenty_lines_and_the_one_that_tags_the_role_is_whole() {
        let h = harness("");
        h.jobs.resumable();
        let root = h.post("surveyor", ROLE, PostKind::Post, None);
        h.jobs.hold(true);
        let [first] = h.tick().try_into().unwrap();
        h.post(ROLE, "", PostKind::Post, Some(root));
        h.jobs.hold(false);
        h.tick();
        assert_eq!(h.row(first).end_reason, Some(EndReason::Waiting));
        h.clock.advance(Duration::from_secs(60));
        let reply = |sender: &str, body: String, tags: &[String]| {
            let new = NewPost {
                sender: sender.to_string(),
                addressee: None,
                kind: PostKind::Post,
                ticket: None,
                reply_to: Some(root),
                body,
            };
            h.store
                .new_post_with(&new, tags, (None, None), None)
                .unwrap()
        };
        // Surveyor tags the role and switchyard in: a topic of three.
        let joining = reply(
            "surveyor",
            "switchyard knows the lanes".to_string(),
            &[ROLE.to_string(), "switchyard".to_string()],
        );
        let replies: Vec<crate::store::Post> = (0..20)
            .map(|n| {
                let sender = if n % 2 == 0 { "surveyor" } else { "switchyard" };
                reply(sender, format!("between us, point {n}"), &[])
            })
            .collect();
        assert!(replies.iter().all(|post| post.addressee == "all"));
        let tagged = reply(
            "switchyard",
            "flywheel: which lane takes this?".to_string(),
            &[ROLE.to_string()],
        );
        h.jobs.hold(true);
        h.tick();
        let [(_, prompt)] = h.jobs.resumed().try_into().unwrap();
        let new = section(&prompt, "What is new");
        let lines: Vec<&str> = new
            .lines()
            .filter(|line| line.starts_with("- P-") && line.contains(" post from "))
            .collect();
        assert_eq!(lines.len(), 20, "{new}");
        for post in &replies {
            assert!(new.contains(&format!("- P-{} post", post.id)), "{new}");
        }
        assert!(
            new.contains(&format!("### P-{} post from switchyard", tagged.id)),
            "{new}"
        );
        // Tagging the role: whole.
        assert!(
            new.contains(&format!("### P-{} post from surveyor", joining.id)),
            "{new}"
        );
        assert!(new.contains("which lane takes this?"), "{new}");
        assert!(
            new.contains(&format!("`yard read --topic {root}`")),
            "{new}"
        );
    }

    #[test]
    fn a_write_made_while_the_session_ran_is_in_its_next_boundary_prompt() {
        let mut h = harness("");
        h.jobs.resumable();
        let t1 = ticket(&h.store, "one", &[]).id;
        let t2 = ticket(&h.store, "two", &[]).id;
        h.settled_park(t1);
        // Both sessions run; the other one writes after t1's prompt was
        // built and before its activation ends.
        h.jobs.hold(true);
        h.park(t1);
        h.park(t2);
        let [_, a2] = h.tick().try_into().unwrap();
        h.clock.advance(Duration::from_secs(60));
        h.writing(Some(a2));
        let line = h
            .store
            .add_journal("held: t-2 waits on the base fix", None)
            .unwrap();
        h.writing(None);
        h.end_all(&[t1, t2]);
        let prompt = h.resumed_park(t1);
        let headlines = section(&prompt, crate::brief::HEADLINES);
        assert!(
            headlines.contains(&format!("journal line J-{} on {t2}", line.id)),
            "{prompt}"
        );
        // Shown once: the prompt after it starts past it.
        h.end_all(&[t1]);
        let again = h.resumed_park(t1);
        assert!(!again.contains(&format!("J-{}", line.id)), "{again}");
    }

    #[test]
    fn a_reply_is_not_a_headline_and_a_topic_opened_is() {
        let mut h = harness("");
        h.jobs.resumable();
        let t1 = ticket(&h.store, "one", &[]).id;
        let t2 = ticket(&h.store, "two", &[]).id;
        h.settled_park(t1);
        let root = h.post("surveyor", ROLE, PostKind::Post, None);
        h.jobs.hold(true);
        h.park(t2);
        let started = h.tick();
        assert_eq!(started.len(), 2);
        let a2 = started
            .iter()
            .copied()
            .find(|id| h.row(*id).ticket == Some(t2))
            .unwrap();
        let topic = started.iter().copied().find(|id| *id != a2).unwrap();
        h.writing(Some(topic));
        let reply = h.post(ROLE, "", PostKind::Post, Some(root));
        h.writing(Some(a2));
        let opened = h.post_on(ROLE, "surveyor", t2);
        h.writing(None);
        h.end_all(&[t2]);
        let prompt = h.resumed_park(t1);
        let headlines = section(&prompt, crate::brief::HEADLINES);
        assert!(
            headlines.contains(&format!("topic opened P-{opened}")),
            "{headlines}"
        );
        assert!(!headlines.contains(&format!("P-{reply}")), "{headlines}");
    }

    #[test]
    fn a_repo_decision_by_another_role_while_the_session_was_idle_is_in_it_whole() {
        let h = harness("");
        h.jobs.resumable();
        let t1 = ticket(&h.store, "one", &[]).id;
        h.settled_park(t1);
        h.clock.advance(Duration::from_secs(3_600));
        let repo = h.store.ticket(t1).unwrap().repo;
        let body = format!(
            "Read at: none.\nNo crate depends on the CLI. {}",
            "Why: ".repeat(120)
        );
        assert!(body.len() > 400);
        // Addressed to switchyard: it starts no activation of the role.
        let new = NewPost {
            sender: "surveyor".to_string(),
            addressee: Some("switchyard".to_string()),
            kind: PostKind::Decision,
            ticket: None,
            reply_to: None,
            body: body.clone(),
        };
        let asked = crate::store::NewReach {
            reach: Some(crate::store::ReachKind::Repo),
            repo: Some(repo.clone()),
            doc: Some("docs/contracts.md".to_string()),
            repos: vec![repo.clone()],
            ..crate::store::NewReach::default()
        };
        let decision = h
            .store
            .new_post_with(&new, &[], (None, None), Some(&asked))
            .unwrap()
            .id;
        let prompt = h.resumed_park(t1);
        let decisions = section(&prompt, "Decisions since you last ran");
        assert!(decisions.contains(&format!("P-{decision}")), "{prompt}");
        assert!(decisions.contains(body.trim()), "{decisions}");
    }

    #[test]
    fn a_changed_charter_reaches_a_resumed_session_whole_and_once() {
        let h = harness("");
        h.jobs.resumable();
        let root = h.post("surveyor", ROLE, PostKind::Post, None);
        let turn = |h: &Harness| {
            h.jobs.hold(true);
            let [id] = h.tick().try_into().unwrap();
            h.post(ROLE, "", PostKind::Post, Some(root));
            h.jobs.hold(false);
            h.tick();
            assert_eq!(h.row(id).end_reason, Some(EndReason::Waiting));
        };
        turn(&h);
        std::fs::write(
            h.config.role(ROLE).charter.unwrap(),
            "# Flywheel\n\nLand tickets, newest rule first.\n",
        )
        .unwrap();
        h.post("surveyor", "", PostKind::Post, Some(root));
        turn(&h);
        h.post("surveyor", "", PostKind::Post, Some(root));
        turn(&h);
        let [(_, first), (_, second)] = h.jobs.resumed().try_into().unwrap();
        assert!(first.contains("replaces the earlier one"), "{first}");
        assert!(first.contains("<yard-fixed>"), "{first}");
        assert!(
            first.contains("Land tickets, newest rule first."),
            "{first}"
        );
        assert!(!second.contains("replaces the earlier one"), "{second}");
        assert!(!second.contains("newest rule first"), "{second}");
    }

    /// One turn of a resumable session on topic `root`: it runs and ends
    /// waiting on its own reply.
    fn waiting_turn(h: &Harness, root: i64) {
        h.jobs.hold(true);
        let [id] = h.tick().try_into().unwrap();
        h.post(ROLE, "", PostKind::Post, Some(root));
        h.jobs.hold(false);
        h.tick();
        assert_eq!(h.row(id).end_reason, Some(EndReason::Waiting));
    }

    fn always_lesson(text: &str, evidence: i64, replaces: Option<i64>) -> NewLesson {
        NewLesson {
            role: ROLE.to_string(),
            kind: LessonKind::Fact,
            scopes: vec!["always".to_string()],
            evidence: format!("P-{evidence}"),
            text: text.to_string(),
            replaces,
        }
    }

    #[test]
    fn a_changed_always_lesson_reaches_a_resumed_session_alone() {
        let h = harness("");
        h.jobs.resumable();
        let root = h.post("surveyor", ROLE, PostKind::Post, None);
        let kept = h
            .store
            .add_lesson(&always_lesson("KEPT-LESSON stays", root, None), 8000)
            .unwrap()
            .id;
        let old = h
            .store
            .add_lesson(&always_lesson("OLD-LESSON goes", root, None), 8000)
            .unwrap()
            .id;
        waiting_turn(&h, root);
        let new = h
            .store
            .add_lesson(&always_lesson("NEW-LESSON comes", root, Some(old)), 8000)
            .unwrap()
            .id;
        h.post("surveyor", "", PostKind::Post, Some(root));
        waiting_turn(&h, root);
        let [(_, prompt)] = h.jobs.resumed().try_into().unwrap();
        let fixed = section(&prompt, "Lessons, always: what changed");
        assert!(
            fixed.contains(&format!("- L-{new}: NEW-LESSON comes")),
            "{prompt}"
        );
        assert!(fixed.contains(&format!("L-{old}")), "{prompt}");
        assert!(!prompt.contains(&format!("L-{kept}")), "{prompt}");
        assert!(!prompt.contains("KEPT-LESSON"), "{prompt}");
        let charter = std::fs::read_to_string(h.config.role(ROLE).charter.unwrap()).unwrap();
        let line = charter
            .lines()
            .rfind(|line| !line.trim().is_empty())
            .unwrap();
        assert!(!prompt.contains(line), "{prompt}");
        assert!(!prompt.contains("## Charter"), "{prompt}");
        assert!(!prompt.contains("## Authority"), "{prompt}");
        assert!(!prompt.contains("## How an activation works"), "{prompt}");
        assert!(prompt.contains("replaces the earlier one"), "{prompt}");
    }

    #[test]
    fn a_changed_charter_reaches_a_resumed_session_without_the_rest_of_the_fixed_part() {
        let h = harness("");
        h.jobs.resumable();
        let root = h.post("surveyor", ROLE, PostKind::Post, None);
        h.store
            .add_lesson(&always_lesson("KEPT-LESSON stays", root, None), 8000)
            .unwrap();
        waiting_turn(&h, root);
        std::fs::write(
            h.config.role(ROLE).charter.unwrap(),
            "# Flywheel\n\nLand tickets, newest rule first.\n",
        )
        .unwrap();
        h.post("surveyor", "", PostKind::Post, Some(root));
        waiting_turn(&h, root);
        let [(_, prompt)] = h.jobs.resumed().try_into().unwrap();
        assert!(prompt.contains("## Charter"), "{prompt}");
        assert!(prompt.contains("newest rule first"), "{prompt}");
        assert!(!prompt.contains("KEPT-LESSON"), "{prompt}");
        assert!(!prompt.contains("## Lessons, always"), "{prompt}");
        assert!(!prompt.contains("## Authority"), "{prompt}");
        assert!(!prompt.contains("## How an activation works"), "{prompt}");
    }

    #[test]
    fn a_session_reset_starts_fresh_with_the_returning_subject_block() {
        let h = harness("");
        h.jobs.resumable();
        let t1 = ticket(&h.store, "one", &[]).id;
        let first = h.settled_park(t1);
        let session = h.row(first).session_id.unwrap();
        assert!(h.store.role_session(session).unwrap().job.is_some());
        assert!(h.store.reset_session(session, "surveyor", "stale").is_err());
        let reset = h
            .store
            .reset_session(session, "owner", "stale context")
            .unwrap();
        assert_eq!(reset.job, None);
        h.park(t1);
        h.jobs.hold(true);
        let [next] = h.tick().try_into().unwrap();
        assert!(h.jobs.resumed().is_empty());
        let brief = h.jobs.started().last().unwrap().brief.clone();
        assert!(
            brief.contains("### Earlier activations on this subject"),
            "{brief}"
        );
        assert!(brief.contains(&format!("- A-{first} ")), "{brief}");
        let row = h.row(next);
        assert_eq!(
            (row.resumes, row.resumed, row.session_id),
            (Some(first), false, Some(session))
        );
        // The fresh conversation is the session's from now on.
        assert_eq!(h.store.role_session(session).unwrap().job, row.handle);
    }

    #[test]
    fn a_full_brief_carries_headlines_without_journal_lines() {
        let mut h = harness("");
        let t1 = ticket(&h.store, "one", &[]).id;
        let t2 = ticket(&h.store, "two", &[]).id;
        h.jobs.hold(true);
        h.park(t2);
        let [a2] = h.tick().try_into().unwrap();
        h.writing(Some(a2));
        let decision = h.decide(t2, "Read at: none.\nSplit it.");
        let line = h
            .store
            .add_journal("why: the split keeps the PR small", None)
            .unwrap();
        h.writing(None);
        h.end_all(&[t2]);
        h.park(t1);
        h.jobs.hold(true);
        h.tick();
        let brief = h.jobs.started().last().unwrap().brief.clone();
        let headlines = section(&brief, crate::brief::HEADLINES);
        assert!(
            headlines.contains(&format!("decision P-{decision} on {t2}")),
            "{headlines}"
        );
        assert!(
            !headlines.contains(&format!("J-{}", line.id)),
            "{headlines}"
        );
        // The journal part carries the line.
        assert!(section(&brief, "Your journal").contains(&format!("J-{}", line.id)));
    }

    #[test]
    fn headlines_past_the_budget_end_with_a_line_whose_read_lists_them() {
        let mut h = harness("headlines_max_bytes = 600");
        h.jobs.resumable();
        let t1 = ticket(&h.store, "one", &[]).id;
        let t2 = ticket(&h.store, "two", &[]).id;
        h.settled_park(t1);
        h.jobs.hold(true);
        h.park(t2);
        let [a2] = h.tick().try_into().unwrap();
        h.writing(Some(a2));
        for n in 0..12 {
            h.clock.advance(Duration::from_secs(60));
            h.store
                .add_journal(&format!("held {n}: {}", "x".repeat(200)), None)
                .unwrap();
        }
        h.writing(None);
        h.end_all(&[t2]);
        let prompt = h.resumed_park(t1);
        let headlines = section(&prompt, crate::brief::HEADLINES);
        assert!(headlines.len() <= 600, "{}", headlines.len());
        let line = headlines
            .lines()
            .find(|line| line.contains("writes left out"))
            .unwrap_or_else(|| panic!("{headlines}"));
        let n: usize = line.split(' ').next().unwrap().parse().unwrap();
        let shown = headlines
            .lines()
            .filter(|line| line.starts_with("- "))
            .count();
        assert_eq!(n + shown, 12, "{headlines}");
        let at = line.split("--since ").nth(1).unwrap().trim_end_matches('`');
        let since = crate::store::parse_at(at).unwrap();
        let listed = h.store.role_writes_since(ROLE, since).unwrap();
        assert!(listed.len() >= n, "{at}: {}", listed.len());
    }

    /// A correction delivered to the session mid-run is not repeated under
    /// "Corrections to your decisions" in the next boundary prompt.
    #[test]
    fn a_correction_delivered_mid_run_is_not_repeated_in_the_boundary_prompt() {
        let mut h = harness("");
        h.jobs.resumable();
        let t1 = ticket(&h.store, "one", &[]).id;
        h.jobs.hold(true);
        h.park(t1);
        let [a1] = h.tick().try_into().unwrap();
        h.writing(Some(a1));
        let mine = h.decide(t1, "Read at: none.\nKeep the old flag.");
        h.writing(None);
        h.end_all(&[t1]);
        let new = NewPost {
            sender: "surveyor".to_string(),
            addressee: Some("switchyard".to_string()),
            kind: PostKind::Decision,
            ticket: Some(t1),
            reply_to: None,
            body: "Read at: none.\nDrop the old flag.".to_string(),
        };
        let asked = crate::store::NewReach {
            replaces: Some(mine),
            ..crate::store::NewReach::default()
        };
        let fix = h
            .store
            .new_post_with(&new, &[], (None, None), Some(&asked))
            .unwrap()
            .id;
        let item = format!("P-{fix}");
        let id = h
            .store
            .queue_send("k", Some(t1), Some(a1), &item, "decision", "text")
            .unwrap()
            .unwrap();
        h.store.answer_send(id, harness::Sent::Sent).unwrap();
        let prompt = h.resumed_park(t1);
        assert!(
            !prompt.contains("## Corrections to your decisions"),
            "{prompt}"
        );
    }

    #[test]
    fn a_correction_comes_ahead_of_the_headlines_and_is_never_cut() {
        let mut h = harness("headlines_max_bytes = 600");
        h.jobs.resumable();
        let t1 = ticket(&h.store, "one", &[]).id;
        let t2 = ticket(&h.store, "two", &[]).id;
        h.jobs.hold(true);
        h.park(t1);
        let [a1] = h.tick().try_into().unwrap();
        h.writing(Some(a1));
        let mine = h.decide(t1, "Read at: none.\nKeep the old flag.");
        h.writing(None);
        h.end_all(&[t1]);
        // Another session of the role fills the headlines past their budget.
        h.jobs.hold(true);
        h.park(t2);
        let [a2] = h.tick().try_into().unwrap();
        h.writing(Some(a2));
        for n in 0..12 {
            h.store
                .add_journal(&format!("held {n}: {}", "x".repeat(200)), None)
                .unwrap();
        }
        h.writing(None);
        h.end_all(&[t2]);
        // Surveyor replaces the session's decision.
        let body = format!("Read at: none.\nDrop the old flag. {}", "z".repeat(500));
        let new = NewPost {
            sender: "surveyor".to_string(),
            addressee: Some("switchyard".to_string()),
            kind: PostKind::Decision,
            ticket: Some(t1),
            reply_to: None,
            body: body.clone(),
        };
        let asked = crate::store::NewReach {
            replaces: Some(mine),
            ..crate::store::NewReach::default()
        };
        let fix = h
            .store
            .new_post_with(&new, &[], (None, None), Some(&asked))
            .unwrap()
            .id;
        let prompt = h.resumed_park(t1);
        let corrections = prompt.find("## Corrections to your decisions").unwrap();
        let headlines = prompt
            .find(&format!("## {}", crate::brief::HEADLINES))
            .unwrap();
        assert!(corrections < headlines, "{prompt}");
        let block = section(&prompt, "Corrections to your decisions");
        assert!(block.contains(&format!("P-{fix} by surveyor")), "{block}");
        assert!(
            block.contains(&format!("corrects your P-{mine}")),
            "{block}"
        );
        // Its first 400 bytes, whatever the headlines' budget.
        let shown = format!("Drop the old flag. {}", "z".repeat(300));
        assert!(block.contains(&shown), "{block}");
        assert!(!block.contains(&"z".repeat(400)), "{block}");
        // Also whole among the new decisions, where it qualifies (F-1509).
        let decisions = section(&prompt, "Decisions since you last ran");
        assert!(decisions.contains(&format!("P-{fix}")), "{decisions}");
        assert!(decisions.contains(&"z".repeat(500)), "{decisions}");
        assert!(section(&prompt, crate::brief::HEADLINES).contains("writes left out"));
    }

    /// The text up to and including the fixed part's closing line.
    fn fixed(text: &str) -> &str {
        let end = text.find(crate::brief::FIXED_CLOSE).unwrap() + crate::brief::FIXED_CLOSE.len();
        &text[..end]
    }

    #[test]
    fn restore_is_a_fresh_brief_with_the_subject_header_and_the_first_briefs_fixed_part() {
        let h = harness("");
        let t1 = ticket(&h.store, "one", &[]).id;
        h.jobs.hold(true);
        h.park(t1);
        let [id] = h.tick().try_into().unwrap();
        let first = h.jobs.started().last().unwrap().brief.clone();
        // A commitment made after the session started.
        h.store
            .add_commitment(
                ROLE,
                &format!("ticket:{t1}:merged"),
                "file the follow-up",
                30,
            )
            .unwrap();
        let restored = h.restore(id, "m1");
        assert_eq!(fixed(&restored), fixed(&first));
        assert!(restored.contains("file the follow-up"), "{restored}");
        // Every part but the subject is the brief built now, byte for byte.
        let fresh = h.fresh(id).framed();
        let subject = section(&fresh, "Subject");
        let header = section(&restored, "Subject");
        assert!(!subject.is_empty() && !header.is_empty());
        assert_eq!(restored, fresh.replacen(subject, header, 1));
        assert!(header.starts_with(&format!("Ticket {t1} (")), "{header}");
        assert!(
            header.contains(&format!("`yard ticket show {t1}`")),
            "{header}"
        );
        assert!(
            header.contains("### The newest posts on the subject\n"),
            "{header}"
        );
    }

    #[test]
    fn a_compaction_restore_recorded_is_counted_once_and_does_not_stop_the_activation() {
        let h = harness("");
        h.post("surveyor", ROLE, PostKind::Post, None);
        h.jobs.hold(true);
        let [id] = h.tick().try_into().unwrap();
        h.restore(id, "m1");
        h.restore(id, "m1");
        assert_eq!(h.store.compactions_recorded(id).unwrap(), 1);
        let session = h.row(id).session_id.unwrap();
        assert_eq!(h.store.role_session(session).unwrap().compactions, 1);
        h.jobs.use_usage(Usage {
            compactions: Some(1),
            ..Usage::default()
        });
        h.jobs.hold(false);
        h.tick();
        h.jobs.use_usage(Usage::default());
        assert_ne!(h.row(id).end_reason, Some(EndReason::Compacted));
        assert!(h.role_alerts().is_empty());
        let [day] = h.store.cost_days(&[ROLE], 1).unwrap().try_into().unwrap();
        assert_eq!((day.compactions, day.sessions), (1, 1));
    }

    #[test]
    fn a_compacted_end_restarts_once_and_a_second_gives_one_alert_with_the_writes() {
        let mut h = harness("");
        h.post("surveyor", ROLE, PostKind::Post, None);
        let [first] = h.tick().try_into().unwrap();
        h.writing(Some(first));
        let wrote = h.post(ROLE, "surveyor", PostKind::Post, None);
        // A write that is no row of `writes`: a miss it marked.
        let miss = h
            .store
            .add_miss(wrote, "context", ROLE, "asked again")
            .unwrap()
            .id;
        h.writing(None);
        h.jobs.use_usage(Usage {
            compactions: Some(1),
            ..Usage::default()
        });
        // The restart, and the role's activation on the alert it was sent.
        let started = h.tick();
        assert_eq!(h.row(first).end_reason, Some(EndReason::Compacted));
        let [second] = started
            .iter()
            .copied()
            .filter(|id| h.row(*id).retry_of == Some(first))
            .collect::<Vec<_>>()
            .try_into()
            .unwrap();
        // The session was reset: the restart is fresh.
        assert!(h.jobs.resumed().is_empty());
        // The restart only marks a miss: the combined alert lists it.
        h.writing(Some(second));
        let miss_two = h
            .store
            .add_miss(wrote, "commitment", ROLE, "dropped it")
            .unwrap()
            .id;
        h.writing(None);
        let [alert] = h.role_alerts().try_into().unwrap();
        assert!(alert.contains("was compacted"), "{alert}");
        assert!(
            alert.contains(&format!(
                "A-{first} wrote: post P-{wrote}, miss marked M-{miss}"
            )),
            "{alert}"
        );
        assert!(h.alerts().is_empty());
        // The second compacted end in the chain starts nothing and gives
        // one alert, carrying the failure and the writes.
        h.tick();
        h.jobs.use_usage(Usage::default());
        assert_eq!(h.row(second).end_reason, Some(EndReason::Compacted));
        assert!(h.rows().iter().all(|row| row.retry_of != Some(second)));
        let of_second = |alerts: Vec<String>| -> Vec<String> {
            let name = format!("A-{second}");
            alerts
                .into_iter()
                .filter(|alert| alert.contains(&name))
                .collect()
        };
        assert!(of_second(h.role_alerts()).is_empty());
        let [failed] = of_second(h.alerts()).try_into().unwrap();
        assert!(failed.contains("twice"), "{failed}");
        assert!(
            failed.contains(&format!("A-{second} wrote: miss marked M-{miss_two}")),
            "{failed}"
        );
    }

    #[test]
    fn with_compaction_hooks_off_the_session_age_rule_decides_not_the_window() {
        // (context, seconds after the last turn, resumed): inside the TTL or
        // under the limit a session resumes, past half the window or not.
        for (context, later, resumed) in [
            (60_000, 0, true),
            (60_000, 7_200, true),
            (200_000, 0, true),
            (200_000, 7_200, false),
        ] {
            let h = harness("compaction_hooks = false\ncompact_window_tokens = 100000");
            h.jobs.resumable();
            let t1 = ticket(&h.store, "one", &[]).id;
            h.jobs.use_usage(Usage {
                last_context: Some(context),
                ..Usage::default()
            });
            h.settled_park(t1);
            h.jobs.use_usage(Usage::default());
            h.clock.advance(Duration::from_secs(later));
            h.park(t1);
            h.jobs.hold(true);
            h.tick();
            assert_eq!(h.jobs.resumed().len() == 1, resumed, "{context} {later}");
        }
    }

    #[test]
    fn a_session_whose_harness_changed_on_the_same_model_starts_fresh() {
        let h = harness("");
        h.jobs.resumable();
        let t1 = ticket(&h.store, "one", &[]).id;
        h.settled_park(t1);
        h.jobs.change_harness();
        h.park(t1);
        h.jobs.hold(true);
        h.tick();
        assert_eq!(h.jobs.resumed(), Vec::new());
    }

    #[test]
    fn a_session_past_the_ttl_over_the_limit_starts_fresh_with_the_whole_final_text_and_findings() {
        use crate::store::{Cause, Held, ReviewKind};
        use crate::types::CommitSha;
        let h = harness("");
        h.jobs.resumable();
        let t1 = ticket(&h.store, "one", &[]).id;
        let lease = Duration::from_secs(3_600);
        h.store.claim(t1, "lane-a", lease).unwrap();
        let run = h.store.start_run(t1, "lane-host").unwrap();
        let review = h.store.new_job(run, t1, JobKind::Review).unwrap().id;
        let commit = CommitSha("c1".to_string());
        let (_, ids) = h
            .store
            .record_review(
                Held {
                    ticket: t1,
                    holder: "lane-a",
                    lease,
                },
                ReviewKind::Code,
                &commit,
                review,
                &[(
                    "the cache is never warmed".to_string(),
                    Cause::Implementation,
                )],
                |id, ids| {
                    crate::conductor::Event::Reviewed {
                        node: None,
                        job: review,
                        review: id,
                        commit: commit.clone(),
                        findings: ids.to_vec(),
                        kind: ReviewKind::Code,
                        causes: vec![Cause::Implementation; ids.len()],
                    }
                    .to_row()
                },
            )
            .unwrap();
        let long = format!("{}END-OF-FINAL-TEXT", "y".repeat(3_000));
        h.jobs.script_text(
            JobKind::Activation,
            JobState::Succeeded,
            JobOutput::None,
            &long,
        );
        h.jobs.use_usage(Usage {
            last_context: Some(200_000),
            ..Usage::default()
        });
        h.settled_park(t1);
        h.jobs.use_usage(Usage::default());
        h.clock.advance(Duration::from_secs(7_200));
        h.park(t1);
        h.jobs.hold(true);
        h.tick();
        assert_eq!(h.jobs.resumed(), Vec::new());
        let started = h.jobs.started();
        let brief = &started.last().unwrap().brief;
        assert!(
            brief.contains("## Handoff from the earlier session"),
            "{brief}"
        );
        assert!(brief.contains(&long), "{brief}");
        assert!(
            brief.contains(&format!("- F-{}: the cache is never warmed", ids[0].0)),
            "{brief}"
        );
    }

    #[test]
    fn the_activation_directory_gets_the_hooks_merged_and_no_other_setting_changed() {
        let dir = crate::testing::TempDir::new("activation-hooks", "merge");
        let path = dir.join(HOOK_SETTINGS);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let theirs = json!({"model": "m", "hooks": {"Stop": [{"hooks": [{"type": "command", "command": "x"}]}]}});
        std::fs::write(&path, theirs.to_string()).unwrap();
        hook_settings(&dir, true).unwrap();
        let read = || -> serde_json::Value {
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap()
        };
        let on = read();
        assert_eq!(on["model"], "m");
        assert_eq!(on["hooks"]["Stop"], theirs["hooks"]["Stop"]);
        assert_eq!(
            on["hooks"]["PreCompact"][0]["hooks"][0]["command"],
            "yard activation compact-note"
        );
        assert_eq!(on["hooks"]["SessionStart"][0]["matcher"], "compact");
        assert_eq!(
            on["hooks"]["SessionStart"][0]["hooks"][0]["command"],
            "yard activation restore"
        );
        hook_settings(&dir, true).unwrap();
        assert_eq!(read(), on);
        hook_settings(&dir, false).unwrap();
        assert_eq!(read(), theirs);
    }

    #[test]
    fn a_start_writes_the_hooks_and_the_window_into_the_job() {
        let h = harness("compact_window_tokens = 120000");
        h.post("surveyor", ROLE, PostKind::Post, None);
        h.jobs.hold(true);
        h.tick();
        let spec = h.jobs.started().last().unwrap().clone();
        let settings = std::fs::read_to_string(spec.worktree.join(HOOK_SETTINGS)).unwrap();
        assert!(settings.contains("yard activation restore"), "{settings}");
        let job = spec.activation.unwrap();
        assert_eq!(job.compact_window_tokens, 120_000);
    }

    #[test]
    fn the_hooks_input_names_the_compaction_by_the_transcripts_last_boundary() {
        let dir = crate::testing::TempDir::new("activation-hooks", "transcript");
        let transcript = dir.join("t.jsonl");
        let lines = [
            json!({"type": "user"}),
            json!({"type": "system", "subtype": "compact_boundary", "uuid": "a",
                   "compactMetadata": {"preTokens": 1}}),
            json!({"type": "system", "subtype": "compact_boundary", "uuid": "b",
                   "compactMetadata": {"preTokens": 155000, "postTokens": 21000}}),
            json!({"type": "user", "isCompactSummary": true}),
        ];
        let text: Vec<String> = lines.iter().map(|line| line.to_string()).collect();
        std::fs::write(&transcript, text.join("\n")).unwrap();
        let hook = json!({"hook_event_name": "SessionStart", "source": "compact",
                          "transcript_path": transcript.display().to_string()});
        assert_eq!(
            compaction_of(&hook),
            (Some(155_000), Some(21_000), Some("turns:0".to_string()))
        );
        let read = json!({"before": 9, "after": null, "mark": "c"});
        assert_eq!(compaction_of(&read), (Some(9), None, Some("c".to_string())));
        assert_eq!(compaction_of(&json!({})), (None, None, None));
    }

    #[test]
    fn the_cost_table_gives_compactions_per_session_and_counts_a_session_on_the_day_it_compacted() {
        let h = harness("activation_max_minutes = 2000");
        // One session compacts twice, another once, on one day.
        h.post("surveyor", ROLE, PostKind::Post, None);
        h.jobs.hold(true);
        let [one] = h.tick().try_into().unwrap();
        h.restore(one, "m1");
        h.restore(one, "m2");
        // It ends the next day: its compactions still count on the first.
        h.clock.advance(DAY);
        h.jobs.hold(false);
        h.tick();
        // The self-improvement run that day is another session.
        let [two] = h
            .rows()
            .iter()
            .filter(|row| row.subject == "improve" && row.state == ActivationState::Running)
            .map(|row| row.id)
            .collect::<Vec<_>>()
            .try_into()
            .unwrap();
        h.restore(two, "m3");
        let (s1, s2) = (h.row(one).session_id, h.row(two).session_id);
        assert_ne!(s1, s2);
        let days = h.store.cost_days(&[ROLE], 2).unwrap();
        let [today, yesterday] = days.try_into().unwrap();
        assert_eq!(yesterday.compactions, 2);
        assert_eq!(yesterday.sessions, 1);
        assert_eq!(
            yesterday.compactions_by_session,
            vec![crate::store::SessionCompactions {
                session: s1,
                compactions: 2
            }]
        );
        assert_eq!(today.compactions, 1);
        assert_eq!(today.sessions, 2);
        let line = crate::cli::cost_line(&today);
        assert!(
            line.contains(&format!(
                "compactions 1 in 2 sessions (session {}: 1)",
                s2.unwrap()
            )),
            "{line}"
        );
    }

    #[test]
    fn a_park_answered_with_yard_answer_counts_in_the_median_wait() {
        let h = harness("");
        let t1 = ticket(&h.store, "one", &[]).id;
        h.park(t1);
        h.clock.advance(Duration::from_secs(120));
        // What `yard answer` writes: the answer, then `unparked` by the role.
        h.store
            .append_event(t1, "questions.answered", &json!({"by": ROLE}))
            .unwrap();
        h.store
            .append_event(t1, "unparked", &json!({"by": ROLE}))
            .unwrap();
        let [day] = h.store.cost_days(&[ROLE], 1).unwrap().try_into().unwrap();
        assert_eq!(day.park_answer_median_ms, Some(120_000.0));
    }

    /// F-1807: an `unparked` that a settle, a diagnose again, an adoption or
    /// a filed capture wrote is no answer, so its time is not in the median.
    #[test]
    fn an_unpark_a_settle_or_a_diagnose_again_wrote_is_not_in_the_median_wait() {
        let h = harness("");
        let t1 = ticket(&h.store, "one", &[]).id;
        h.park(t1);
        h.clock.advance(Duration::from_secs(60));
        h.store
            .append_event(t1, "unparked", &json!({"by": ROLE}))
            .unwrap();
        for record in [
            "findings.settled",
            "diagnose.again",
            "head.adopted",
            "capture.filed",
        ] {
            h.park(t1);
            h.clock.advance(Duration::from_secs(3600));
            h.store
                .append_event(t1, record, &json!({"by": ROLE}))
                .unwrap();
            h.store
                .append_event(t1, "unparked", &json!({"by": ROLE}))
                .unwrap();
        }
        let [day] = h.store.cost_days(&[ROLE], 1).unwrap().try_into().unwrap();
        assert_eq!(day.park_answer_median_ms, Some(60_000.0));
    }

    #[test]
    fn the_cost_table_lists_a_wake_after_the_cache_lifetime_and_the_park_to_answer_time() {
        let h = harness("");
        h.jobs.resumable();
        let t1 = ticket(&h.store, "one", &[]).id;
        h.settled_park(t1);
        h.clock.advance(Duration::from_secs(2 * 60 * 60));
        h.jobs.use_usage(Usage {
            cache_write_tokens: Some(30_000),
            cost_usd: Some(2.0),
            ..Usage::default()
        });
        let late = h.settled_park(t1);
        h.jobs.use_usage(Usage::default());
        assert!(h.row(late).resumed);
        h.park(t1);
        h.clock.advance(Duration::from_secs(90));
        h.store
            .append_event(t1, "unparked", &json!({"by": ROLE}))
            .unwrap();
        let [day] = h.store.cost_days(&[ROLE], 1).unwrap().try_into().unwrap();
        assert_eq!(
            day.late_wakes,
            vec![crate::store::LateWake {
                activation: late,
                cache_write: Some(30_000)
            }]
        );
        assert_eq!(day.park_answer_median_ms, Some(90_000.0));
        // The priced figure of section 6, summed per kind of session.
        assert_eq!(day.cost_by_kind.get("ticket"), Some(&2.0));
    }

    /// A role's helper jobs (`docs/design/harness.md`, section 1, H9).
    mod helpers {
        use super::*;
        use crate::store::{Delegated, Helper};
        use crate::types::JobId;

        /// A harness whose activation runs, held, and whose store runs with
        /// that activation's token behind it. Returns it and the id.
        fn running() -> (Harness, i64) {
            let h = harness("");
            h.jobs.hold(true);
            h.post("surveyor", ROLE, PostKind::Post, None);
            let [id] = h.tick().try_into().unwrap();
            let h = Harness {
                store: h.store.with_activation(id, ROLE),
                ..h
            };
            (h, id)
        }

        fn run(h: &Harness, model: &str) -> Result<Helper, String> {
            run_helper(&h.store, &h.config, &h.jobs, model, "Read the diff.", None)
        }

        fn wait(h: &Harness, helper: &Helper) -> Helper {
            wait_helper(&h.store, &h.jobs, helper.id, Some(ROLE), &mut || false).unwrap()
        }

        #[test]
        fn an_activation_starts_a_helper_of_its_own_with_no_token() {
            let (h, id) = running();
            let helper = run(&h, "model-a").unwrap();
            assert_eq!(helper.parent, Some(id));
            assert_eq!(helper.role, ROLE);
            assert_eq!(helper.state, None);
            assert!(helper.key.starts_with("t-0-helper-"), "{}", helper.key);
            assert_eq!(crate::worker::key_kind(&helper.key), Some(JobKind::Helper));
            assert!(helper.handle.is_some());
            let spec = h.jobs.started().pop().unwrap();
            assert_eq!(spec.kind, JobKind::Helper);
            assert_eq!(spec.brief, "Read the diff.");
            assert_eq!(spec.token, None);
            let job = spec.activation.unwrap();
            assert_eq!((job.id, job.model.as_str()), (id, "model-a"));
            assert!(job.token.is_empty(), "a helper holds no token");
            // In the activation's own directory, until its limit.
            assert_eq!(spec.worktree, h._dir.to_path_buf());
            assert!(
                job.timeout_ms > 0 && job.timeout_ms <= 30 * 60_000,
                "{}",
                job.timeout_ms
            );
            // It is a job of no ticket's run, and its parent is the activation.
            let (kind, run, parent) = h.store.job_row_place(helper.id).unwrap();
            assert_eq!((kind.as_str(), run, parent), ("helper", None, Some(id)));
        }

        #[test]
        fn a_helper_is_refused_outside_an_activation_and_on_a_harness_with_no_environment() {
            let (h, id) = running();
            let error = run(&h, "fiber/gpt").unwrap_err();
            assert!(error.contains("carries_env = false"), "{error}");
            assert!(error.contains("harness fiber"), "{error}");
            let error = run(&h, "unknown-model").unwrap_err();
            assert!(error.contains("no [harness] serves"), "{error}");
            let outside = Harness {
                store: h.store.without_activation(),
                ..h
            };
            let error = run(&outside, "model-a").unwrap_err();
            assert!(error.contains("only from an activation"), "{error}");
            // Nothing started but the activation, and no row was written.
            assert_eq!(outside.jobs.started().len(), 1);
            assert!(outside.store.helpers(id, false).unwrap().is_empty());
        }

        #[test]
        fn an_ended_activation_starts_no_helper() {
            let (h, id) = running();
            h.store.stop_activation(id).unwrap();
            h.tick();
            let error = run(&h, "model-a").unwrap_err();
            assert!(error.contains("not running"), "{error}");
        }

        #[test]
        fn wait_prints_a_done_helpers_text_and_exits_0() {
            let (h, _) = running();
            h.jobs.script_text(
                JobKind::Helper,
                JobState::Succeeded,
                JobOutput::None,
                "The diff renames one field.\n",
            );
            let helper = run(&h, "model-a").unwrap();
            h.jobs.hold(false);
            let ended = wait(&h, &helper);
            assert_eq!(ended.state, Some(JobState::Succeeded));
            assert_eq!(ended.reason, None);
            let out = helper_output(&ended).unwrap();
            assert_eq!(
                (out.text.as_str(), out.code, out.notes.len()),
                ("The diff renames one field.\n", 0, 0)
            );
            // Read again later, by a later activation of the role, it is the same.
            let again = wait(&h, &helper);
            assert_eq!(helper_output(&again).unwrap(), out);
        }

        #[test]
        fn wait_tells_an_empty_answer_from_a_failure() {
            let (h, _) = running();
            h.jobs
                .script_text(JobKind::Helper, JobState::Succeeded, JobOutput::None, "");
            h.jobs.script_text(
                JobKind::Helper,
                JobState::Failed,
                JobOutput::None,
                "reading\ncargo: the build ran out of disk\nSTATUS: ERROR\n",
            );
            let empty = run(&h, "model-a").unwrap();
            let failed = run(&h, "model-a").unwrap();
            h.jobs.hold(false);
            let out = helper_output(&wait(&h, &empty)).unwrap();
            assert_eq!(
                (out.text.as_str(), out.code, out.notes),
                ("", 0, vec!["the helper ended with no text".to_string()])
            );
            let out = helper_output(&wait(&h, &failed)).unwrap();
            assert_eq!(
                (out.text.as_str(), out.code, out.notes),
                (
                    "",
                    1,
                    vec!["failed: cargo: the build ran out of disk".to_string()]
                )
            );
        }

        #[test]
        fn a_failure_reason_in_the_harness_errors_is_the_recorded_reason() {
            let (h, _) = running();
            h.jobs.script_text(
                JobKind::Helper,
                JobState::Failed,
                JobOutput::None,
                "some model text\n",
            );
            h.jobs
                .script_errors(JobKind::Helper, "starting\nrate limit: try at 5pm\n");
            let failed = run(&h, "model-a").unwrap();
            h.jobs.hold(false);
            let out = helper_output(&wait(&h, &failed)).unwrap();
            assert_eq!(
                (out.code, out.notes),
                (1, vec!["failed: rate limit: try at 5pm".to_string()])
            );
        }

        #[test]
        fn only_the_helpers_own_role_waits_for_it() {
            let (h, _) = running();
            let helper = run(&h, "model-a").unwrap();
            let error = wait_helper(&h.store, &h.jobs, helper.id, Some("surveyor"), &mut || {
                false
            })
            .unwrap_err();
            assert!(error.contains("not surveyor's"), "{error}");
            // A job that is not a helper is no helper to wait for.
            let error =
                wait_helper(&h.store, &h.jobs, JobId(999), Some(ROLE), &mut || false).unwrap_err();
            assert!(error.contains("no helper job 999"), "{error}");
        }

        #[test]
        fn a_waiter_that_leaves_stops_waiting_and_the_helper_runs_on() {
            let (h, _) = running();
            let helper = run(&h, "model-a").unwrap();
            let error =
                wait_helper(&h.store, &h.jobs, helper.id, Some(ROLE), &mut || true).unwrap_err();
            assert!(error.contains("stopped waiting"), "{error}");
            assert_eq!(h.store.helper(helper.id).unwrap().state, None);
        }

        #[test]
        fn ending_the_activation_cancels_its_helpers_and_wait_says_so() {
            let (h, id) = running();
            let helper = run(&h, "model-a").unwrap();
            h.store.stop_activation(id).unwrap();
            h.tick();
            assert_eq!(h.row(id).end_reason, Some(EndReason::Stopped));
            assert!(
                h.jobs.stopped().contains(&helper.key),
                "{:?}",
                h.jobs.stopped()
            );
            let ended = h.store.helper(helper.id).unwrap();
            assert!(ended.cancelled());
            let out = helper_output(&ended).unwrap();
            assert_eq!(
                (out.text.as_str(), out.code, out.notes),
                (
                    "",
                    1,
                    vec![format!("cancelled: activation A-{id} ended (stopped)")]
                )
            );
            // A stopped helper whose usage could not be read is unknown, not 0.
            assert_eq!(
                h.row(id).delegated,
                Delegated {
                    jobs: 1,
                    tokens: None,
                    unknown: 1
                }
            );
            assert_eq!(h.row(id).delegated.words(), "1 job, unknown tokens");
        }

        /// F-2407: a helper's own cost counts in its activation's kind of
        /// session, beside the activation's own.
        #[test]
        fn a_helpers_cost_counts_under_its_activations_kind_of_session() {
            let (h, id) = running();
            let helper = h.store.new_helper("model-a").unwrap();
            h.store
                .finish_helper(
                    helper.id,
                    JobState::Succeeded,
                    "",
                    (
                        Some(10),
                        &Usage {
                            cost_usd: Some(5.0),
                            ..Usage::default()
                        },
                    ),
                    None,
                )
                .unwrap();
            h.jobs.use_usage(Usage {
                cost_usd: Some(1.0),
                ..Usage::default()
            });
            h.jobs.hold(false);
            h.tick();
            assert!(h.row(id).ended_at.is_some());
            let [day] = h.store.cost_days(&[ROLE], 1).unwrap().try_into().unwrap();
            assert_eq!(day.cost_by_kind.values().sum::<f64>(), 6.0);
            assert_eq!(day.cost_by_kind.len(), 1, "{:?}", day.cost_by_kind);
        }

        #[test]
        fn a_helper_that_ended_before_its_activation_keeps_its_end() {
            let (h, id) = running();
            h.jobs.script_text(
                JobKind::Helper,
                JobState::Succeeded,
                JobOutput::None,
                "done reading",
            );
            let helper = run(&h, "model-a").unwrap();
            // The activation's session exits; its helper had already ended.
            h.jobs.hold(false);
            h.tick();
            assert!(h.row(id).ended_at.is_some());
            let ended = h.store.helper(helper.id).unwrap();
            assert_eq!(
                (ended.state, ended.tokens),
                (Some(JobState::Succeeded), Some(100))
            );
            assert!(!h.jobs.stopped().contains(&helper.key));
        }

        #[test]
        fn delegated_figures_are_sums_over_helper_rows_and_count_in_the_day() {
            let (h, id) = running();
            assert_eq!(
                h.row(id).delegated,
                Delegated {
                    jobs: 0,
                    tokens: Some(0),
                    unknown: 0
                }
            );
            let first = run(&h, "model-a").unwrap();
            let second = run(&h, "model-a").unwrap();
            let before = h.store.activation_tokens_today(ROLE).unwrap();
            h.jobs.hold(false);
            h.jobs.use_tokens(Some(250));
            wait(&h, &first);
            // A helper that reports no usage adds 0 to the day and makes the
            // total unknown in part, never a silent 0.
            h.jobs.use_tokens(None);
            wait(&h, &second);
            let row = h.row(id);
            assert_eq!(
                row.delegated,
                Delegated {
                    jobs: 2,
                    tokens: Some(250),
                    unknown: 1
                }
            );
            assert_eq!(
                row.delegated.words(),
                "2 jobs, at least 250 tokens (1 of them unknown)"
            );
            let line = crate::cli::activation_line(&row);
            assert!(
                line.contains(" delegated 2 jobs, at least 250 tokens (1 of them unknown) "),
                "{line}"
            );
            assert_eq!(h.store.activation_tokens_today(ROLE).unwrap(), before + 250);
        }

        #[test]
        fn a_helper_whose_activation_ended_while_it_started_is_stopped() {
            let (h, id) = running();
            // The row is made; the activation ends and cancels it before the
            // runner has the job.
            let helper = h.store.new_helper("model-a").unwrap();
            h.store.stop_activation(id).unwrap();
            h.tick();
            assert!(h.store.helper(helper.id).unwrap().cancelled());
            let spec = h.jobs.started().pop().unwrap();
            let handle = h.jobs.start(&helper.key, &spec).unwrap();
            let error = settle_started(&h.store, &h.jobs, &helper, &handle).unwrap_err();
            assert!(error.contains("ended before"), "{error}");
            assert!(
                h.jobs.stopped().contains(&helper.key),
                "{:?}",
                h.jobs.stopped()
            );
        }

        #[test]
        fn a_helper_row_whose_start_never_came_is_failed_not_waited_on_for_ever() {
            let (h, id) = running();
            let helper = h.store.new_helper("model-a").unwrap();
            // A start still on its way is left alone.
            poll_helpers(&h.store, &h.jobs, id).unwrap();
            assert_eq!(h.store.helper(helper.id).unwrap().state, None);
            // The service went down between the row and the start.
            h.clock.advance(HELPER_START_GRACE + Duration::from_secs(1));
            let ended = wait(&h, &helper);
            assert_eq!(ended.state, Some(JobState::Failed));
            let out = helper_output(&ended).unwrap();
            assert_eq!(out.code, 1);
            assert!(
                out.notes[0].contains("start was interrupted"),
                "{:?}",
                out.notes
            );
        }

        #[test]
        fn the_tick_records_a_helper_nobody_waits_for() {
            let (h, id) = running();
            let helper = run(&h, "model-a").unwrap();
            // Its helper ends; nobody waits for it.
            h.jobs.hold(false);
            poll_helpers(&h.store, &h.jobs, id).unwrap();
            let ended = h.store.helper(helper.id).unwrap();
            assert_eq!(ended.state, Some(JobState::Succeeded));
            assert_eq!(ended.tokens, Some(100));
        }
    }
}
