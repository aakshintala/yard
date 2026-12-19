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

mod helpers;

#[cfg(test)]
use helpers::{HELPER_START_GRACE, settle_started};
use helpers::{cancel_helpers, poll_helpers};
pub use helpers::{helper_output, run_helper, wait_helper};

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
mod tests {
    mod declared;
    mod pass;
    mod standing;
    mod standup;

    use std::path::Path;
    use std::sync::Arc;
    use std::time::Duration;

    use serde_json::json;

    use super::*;
    use crate::ports::clock::fake::FakeClock;
    use crate::ports::job_runner::JobOutput;
    use crate::ports::job_runner::Usage;
    use crate::ports::job_runner::fake::FakeJobRunner;
    use crate::store::testing::ticket;
    use crate::store::{
        ActivationState, EndReason, LessonKind, NewLesson, NewPost, PostFilter, PostKind,
        SessionDay, SubjectKind,
    };

    const ROLE: &str = "flywheel";
    const DAY: Duration = Duration::from_secs(24 * 60 * 60);

    struct Harness {
        store: Store,
        clock: Arc<FakeClock>,
        config: Config,
        jobs: FakeJobRunner,
        /// Holds the role's charter; removed when the harness drops.
        _dir: crate::testing::TempDir,
    }

    impl Harness {
        fn tick(&self) -> Vec<i64> {
            tick(&self.store, &self.config, &self.jobs).unwrap()
        }

        fn rows(&self) -> Vec<Activation> {
            let mut rows = self.store.activations(None, None).unwrap();
            rows.reverse();
            rows
        }

        fn row(&self, id: i64) -> Activation {
            self.store.activation(id).unwrap()
        }

        fn post(&self, sender: &str, to: &str, kind: PostKind, reply_to: Option<i64>) -> i64 {
            let new = NewPost {
                sender: sender.to_string(),
                addressee: reply_to.is_none().then(|| to.to_string()),
                kind,
                ticket: None,
                reply_to,
                body: "hello".to_string(),
            };
            self.store.new_post(&new).unwrap().id
        }

        /// `post` on `ticket`: a root, or a reply to `reply_to`.
        fn post_on(&self, sender: &str, to: &str, ticket: TicketId) -> i64 {
            let new = NewPost {
                sender: sender.to_string(),
                addressee: Some(to.to_string()),
                kind: PostKind::Post,
                ticket: Some(ticket),
                reply_to: None,
                body: "about the ticket".to_string(),
            };
            self.store.new_post(&new).unwrap().id
        }

        fn alerts(&self) -> Vec<String> {
            let filter = PostFilter {
                addressee: "owner",
                after: 0,
                kind: Some(PostKind::Alert),
                open_questions: false,
            };
            self.store
                .read_posts(&filter)
                .unwrap()
                .into_iter()
                .filter(|post| post.kind == PostKind::Alert)
                .map(|post| format!("{}\n\n{}", post.body, post.detail.unwrap_or_default()))
                .collect()
        }

        fn park(&self, ticket: TicketId) -> i64 {
            self.park_saying(ticket, "job_failed")
        }

        fn park_saying(&self, ticket: TicketId, reason: &str) -> i64 {
            let payload = json!({"step": "build", "reason": reason});
            self.store
                .append_event(ticket, "parked", &payload)
                .unwrap()
                .seq
        }
    }

    /// A store and config where `flywheel` activates with `role` added to
    /// its table, and a daily budget unless `role` sets one.
    fn harness(role: &str) -> Harness {
        let budget = match role.contains("max_tokens_per_day") {
            true => "",
            false => "max_tokens_per_day = 100000000\n",
        };
        build(&format!("{budget}{role}"))
    }

    /// [`harness`] with the role's table as written: no budget unless it
    /// sets one.
    fn build(role: &str) -> Harness {
        let dir = crate::testing::TempDir::new("activation-charter", "build");
        let charter = dir.join("charter.md");
        let text = format!(
            "# Flywheel\n\nLand tickets.\n{}",
            crate::config::testing::MAY_DECIDE
        );
        std::fs::write(&charter, text).unwrap();
        // Another role's table may name the same charter.
        let role = role.replace("{CHARTER}", &format!("{:?}", charter.display().to_string()));
        let role = role.as_str();
        let briefs = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
        let text = crate::config::testing::text("yard.db").replacen(
            "briefs = \"briefs\"",
            &format!("briefs = {:?}", briefs.display().to_string()),
            1,
        ) + &crate::config::testing::authority(dir.path())
            // Two roles or more need a chair named (roles.md section 4).
            + &format!("standup_chair = \"{ROLE}\"\n")
            + &format!(
                "\n[roles.{ROLE}]\ncharter = {:?}\n\
             model = {{ model = \"model-a\", effort = \"medium\", family = \"family-a\" }}\n{role}\n",
                charter.display().to_string()
            );
        let config = Config::parse(&text, Path::new("")).unwrap();
        let clock = Arc::new(FakeClock::new(crate::types::Timestamp(1_000)));
        let store = Store::in_memory(clock.clone())
            .unwrap()
            .with_routing(config.park_routing());
        Harness {
            store,
            clock,
            config,
            jobs: FakeJobRunner::new(),
            _dir: dir,
        }
    }

    #[test]
    fn a_triage_note_from_the_owner_starts_the_role_on_the_triage_brief() {
        let h = harness("");
        let note = h.store.joined(|| {
            let id = h.post("owner", ROLE, PostKind::Post, None);
            h.store.mark_triage(id).map(|()| id)
        });
        let note = note.unwrap();
        let [row] = h.rows().try_into().unwrap();
        assert_eq!(row.subject, format!("post:{note}"));
        assert_eq!(h.tick(), vec![row.id]);
        let [spec] = h.jobs.started().try_into().unwrap();
        for said in [
            "### Triage",
            "Do not answer for them.",
            // The role's own charter line, read from its file.
            "- flywheel: Land tickets.",
            &format!("Triage the owner's new thread P-{note}"),
        ] {
            assert!(spec.brief.contains(said), "{said}\n{}", spec.brief);
        }
    }

    #[test]
    fn a_topic_opened_to_the_role_starts_one_its_reply_and_close_settle() {
        let h = harness("");
        let root = h.post("surveyor", ROLE, PostKind::Post, None);
        let [row] = h.rows().try_into().unwrap();
        assert_eq!(
            (row.subject.as_str(), row.state),
            (format!("topic:{root}").as_str(), ActivationState::Queued)
        );
        assert_eq!(h.tick(), vec![row.id]);
        let [spec] = h.jobs.started().try_into().unwrap();
        assert_eq!(spec.kind, JobKind::Activation);
        let job = spec.activation.unwrap();
        assert_eq!((job.id, job.model.as_str()), (row.id, "model-a:medium"));
        assert!(spec.brief.contains(&format!("Settle topic P-{root}")));
        let running = h.row(row.id);
        assert_eq!(running.state, ActivationState::Running);
        assert_eq!(running.key.as_deref(), Some(row.job_key().as_str()));
        // The job's session replies and closes the topic.
        h.post(ROLE, "", PostKind::Post, Some(root));
        h.store.resolve_topic(root, "yardd", Some("done")).unwrap();
        assert!(h.tick().is_empty());
        let ended = h.row(row.id);
        assert_eq!(ended.end_reason, Some(EndReason::Settled));
        assert_eq!(h.rows().len(), 1, "a settled activation starts nothing");
    }

    #[test]
    fn an_owners_note_starts_a_post_activation_its_reply_settles() {
        let h = harness("");
        let note = h.post("owner", ROLE, PostKind::Post, None);
        let [row] = h.rows().try_into().unwrap();
        assert_eq!(row.subject, format!("post:{note}"));
        assert!(row.uncapped);
        h.tick();
        h.post(ROLE, "", PostKind::Post, Some(note));
        h.tick();
        assert_eq!(h.row(row.id).end_reason, Some(EndReason::Settled));
        assert_eq!(h.rows().len(), 1);
    }

    #[test]
    fn a_brief_records_the_roles_first_pick_up_of_the_posts_it_shows() {
        let h = harness("");
        let note = h.post("owner", ROLE, PostKind::Post, None);
        h.tick();
        let [spec] = h.jobs.started().try_into().unwrap();
        assert!(spec.brief.contains(&format!("### P-{note} ")));
        let first = h.store.pickups_in(note).unwrap();
        assert_eq!(
            first[&note],
            [crate::store::Pickup {
                role: ROLE.to_string(),
                at: crate::types::Timestamp(1_000)
            }]
        );
        // A later pick-up of the same post changes nothing.
        h.clock.advance(Duration::from_secs(60));
        h.store.pick_up(ROLE, &[note]).unwrap();
        assert_eq!(h.store.pickups_in(note).unwrap(), first);
    }

    #[test]
    fn starting_records_the_brief_and_marks_its_lessons_applied() {
        let h = harness("");
        let evidence = h.post("owner", "surveyor", PostKind::Post, None);
        let new = NewLesson {
            role: ROLE.to_string(),
            kind: LessonKind::Fact,
            scopes: vec!["always".to_string()],
            evidence: format!("P-{evidence}"),
            text: "quote every URL in zsh".to_string(),
            replaces: None,
        };
        let lesson = h.store.add_lesson(&new, 8000).unwrap().id;
        h.post("surveyor", ROLE, PostKind::Post, None);
        let [id] = h.tick().try_into().unwrap();
        let row = h.row(id);
        assert_eq!(row.lessons_applied, vec![lesson]);
        let lesson = h.store.lesson(lesson).unwrap();
        assert_eq!(lesson.last_applied_activation, Some(id));
        assert_eq!(lesson.last_applied_at, row.started_at);
        assert!(row.brief_bytes.unwrap() > row.stable_bytes.unwrap());
        assert_eq!(row.stable_hash.as_ref().map(String::len), Some(64));
    }

    #[test]
    fn two_activations_on_different_subjects_share_the_stable_part() {
        let h = harness("");
        h.post("surveyor", ROLE, PostKind::Post, None);
        h.post("owner", ROLE, PostKind::Post, None);
        let [one, two] = h.tick().try_into().unwrap();
        let (one, two) = (h.row(one), h.row(two));
        assert_ne!(one.subject, two.subject);
        assert_eq!(one.stable_bytes, two.stable_bytes);
        assert_eq!(one.stable_hash, two.stable_hash);
    }

    #[test]
    fn two_parks_on_one_ticket_run_in_turn_and_two_tickets_run_together() {
        let h = harness("");
        let (t1, t2) = (
            ticket(&h.store, "one", &[]).id,
            ticket(&h.store, "two", &[]).id,
        );
        h.park(t1);
        h.store.append_event(t1, "unparked", &json!({})).unwrap();
        h.park(t1);
        h.park(t2);
        let [a, b, c] = h.rows().try_into().unwrap();
        assert_eq!(
            (a.ticket, b.ticket, c.ticket),
            (Some(t1), Some(t1), Some(t2))
        );
        assert_eq!(h.tick(), vec![a.id, c.id]);
        assert_eq!(h.row(b.id).state, ActivationState::Queued);
        // The first ends (its park was released), then the second starts;
        // the park on the other ticket is still there, so it restarts.
        let next = h.tick();
        assert_eq!(next[0], b.id);
        assert_eq!(h.row(a.id).end_reason, Some(EndReason::Settled));
        assert_eq!(h.row(next[1]).retry_of, Some(c.id));
    }

    #[test]
    fn max_parallel_holds_the_rest_queued() {
        let h = harness("max_parallel = 1");
        h.jobs.hold(true);
        h.post("surveyor", ROLE, PostKind::Post, None);
        h.post("switchyard", ROLE, PostKind::Post, None);
        assert_eq!(h.tick().len(), 1);
        assert!(h.tick().is_empty());
        h.jobs.hold(false);
        assert_eq!(h.tick().len(), 1);
    }

    #[test]
    fn an_unsettled_end_starts_once_more_then_alerts_the_owner() {
        let h = harness("");
        h.post("surveyor", ROLE, PostKind::Post, None);
        let [first] = h.tick().try_into().unwrap();
        // The job exits without posting: the role still owes.
        let [second] = h.tick().try_into().unwrap();
        assert_eq!(h.row(first).end_reason, Some(EndReason::Unsettled));
        assert_eq!(h.row(second).retry_of, Some(first));
        assert!(h.tick().is_empty());
        assert_eq!(h.row(second).end_reason, Some(EndReason::Unsettled));
        let [alert] = h.alerts().try_into().unwrap();
        assert!(alert.contains(&format!("A-{second}")) && alert.contains("twice"));
        assert!(h.tick().is_empty());
        assert_eq!(h.rows().len(), 2);
    }

    /// `yardd` stops and starts again a minute later: a new run.
    fn restart_yardd(h: &Harness) {
        h.clock.advance(Duration::from_secs(60));
        h.store.start_yardd_run().unwrap();
    }

    /// t-1114: an activation left running across a restart of `yardd`,
    /// whose job the restart cut off, ends `interrupted`: after an
    /// unsettled one on the same subject it raises no "failed twice"
    /// alert and is queued again.
    #[test]
    fn an_activation_cut_off_by_a_restart_after_an_unsettled_one_is_queued_again_with_no_alert() {
        let h = harness("");
        h.store.start_yardd_run().unwrap();
        h.post("surveyor", ROLE, PostKind::Post, None);
        // The first exits without posting: unsettled, and started again.
        let [first] = h.tick().try_into().unwrap();
        // The restart is running when yardd restarts, and its job is lost.
        h.jobs.script_cut(JobKind::Activation);
        let [second] = h.tick().try_into().unwrap();
        h.jobs.hold(true);
        assert!(h.tick().is_empty());
        assert_eq!(h.row(second).state, ActivationState::Running);
        assert_eq!(h.row(first).end_reason, Some(EndReason::Unsettled));
        assert_eq!(h.row(second).retry_of, Some(first));
        restart_yardd(&h);
        h.jobs.hold(false);
        let [third] = h.tick().try_into().unwrap();
        assert_eq!(h.row(second).end_reason, Some(EndReason::Interrupted));
        assert_eq!(h.row(third).retry_of, Some(second));
        assert!(h.alerts().is_empty(), "{:?}", h.alerts());
        // A real failure after it is the second in a row: the interrupted
        // one is skipped, so it alerts (D-1114-1, 3).
        assert!(h.tick().is_empty());
        assert_eq!(h.row(third).end_reason, Some(EndReason::Unsettled));
        let [alert] = h.alerts().try_into().unwrap();
        assert!(alert.contains(&format!("A-{third}")) && alert.contains("twice"));
    }

    /// A failed resume of an interrupted activation is the free one, as a
    /// failed resume of a settled one: its fresh start still gets its retry.
    #[test]
    fn a_failed_resume_of_an_interrupted_activation_does_not_use_up_the_fresh_starts_retry() {
        let h = harness("");
        h.jobs.resumable();
        h.store.start_yardd_run().unwrap();
        h.jobs.script_cut(JobKind::Activation);
        h.jobs.hold(true);
        h.park(ticket(&h.store, "one", &[]).id);
        let [first] = h.tick().try_into().unwrap();
        restart_yardd(&h);
        h.jobs.hold(false);
        for _ in 0..2 {
            h.jobs
                .script(JobKind::Activation, JobState::Failed, JobOutput::None);
        }
        let [resumed] = h.tick().try_into().unwrap();
        assert_eq!(h.row(first).end_reason, Some(EndReason::Interrupted));
        assert_eq!(h.row(resumed).retry_of, Some(first));
        assert!(h.row(resumed).resumed);
        let [fresh] = h.tick().try_into().unwrap();
        assert_eq!(h.row(fresh).retry_of, Some(resumed));
        // The fresh start fails: it is restarted once, and nothing alerts.
        let [again] = h.tick().try_into().unwrap();
        assert_eq!(h.row(fresh).end_reason, Some(EndReason::Failed));
        assert_eq!(h.row(again).retry_of, Some(fresh));
        assert!(h.alerts().is_empty(), "{:?}", h.alerts());
    }

    /// D-1114-1, 2: a job the new run saw still running, that ends lost
    /// later while yardd stays up, is a real failure and alerts.
    #[test]
    fn a_job_that_survived_the_restart_and_is_lost_later_fails_and_alerts() {
        let h = harness("");
        h.store.start_yardd_run().unwrap();
        h.post("surveyor", ROLE, PostKind::Post, None);
        let [first] = h.tick().try_into().unwrap();
        h.jobs.script_cut(JobKind::Activation);
        let [second] = h.tick().try_into().unwrap();
        h.jobs.hold(true);
        assert!(h.tick().is_empty());
        restart_yardd(&h);
        // The new run finds it still running.
        assert!(h.tick().is_empty());
        assert_eq!(h.row(second).state, ActivationState::Running);
        h.jobs.hold(false);
        assert!(h.tick().is_empty());
        assert_eq!(h.row(first).end_reason, Some(EndReason::Unsettled));
        assert_eq!(h.row(second).end_reason, Some(EndReason::Failed));
        let [alert] = h.alerts().try_into().unwrap();
        assert!(alert.contains(&format!("A-{second}")) && alert.contains("twice"));
    }

    /// D-1114-1, 2: a job lost while yardd stays up is a real failure, and
    /// a second one in a row still alerts.
    #[test]
    fn a_job_lost_while_yardd_stays_up_fails_and_a_second_alerts() {
        let h = harness("");
        h.store.start_yardd_run().unwrap();
        h.post("surveyor", ROLE, PostKind::Post, None);
        h.jobs.script_cut(JobKind::Activation);
        h.jobs.script_cut(JobKind::Activation);
        let [first] = h.tick().try_into().unwrap();
        let [second] = h.tick().try_into().unwrap();
        assert_eq!(h.row(first).end_reason, Some(EndReason::Failed));
        assert!(h.tick().is_empty());
        assert_eq!(h.row(second).end_reason, Some(EndReason::Failed));
        let [alert] = h.alerts().try_into().unwrap();
        assert!(alert.contains(&format!("A-{second}")) && alert.contains("twice"));
    }

    /// t-1075: a ticket closed while its park activation fails a second
    /// time raises no "failed twice" alert, and nothing restarts.
    #[test]
    fn closing_a_ticket_with_two_failed_activations_on_it_raises_no_alert() {
        let h = harness("");
        let t1 = ticket(&h.store, "one", &[]).id;
        for _ in 0..2 {
            h.jobs
                .script(JobKind::Activation, JobState::Failed, JobOutput::None);
        }
        h.park(t1);
        let [first] = h.tick().try_into().unwrap();
        let [second] = h.tick().try_into().unwrap();
        assert_eq!(h.row(first).end_reason, Some(EndReason::Failed));
        h.store.close_ticket(t1).unwrap();
        assert!(h.tick().is_empty());
        assert_eq!(h.row(second).end_reason, Some(EndReason::Failed));
        assert!(h.alerts().iter().all(|alert| !alert.contains("twice")));
        assert!(h.tick().is_empty());
        assert_eq!(h.rows().len(), 2);
    }

    /// D-1075-1: a topic closed before its activation fails a second time
    /// raises no alert; an open one still does.
    #[test]
    fn a_topic_closed_before_the_second_failure_raises_no_alert() {
        let h = harness("");
        let root = h.post("surveyor", ROLE, PostKind::Post, None);
        for _ in 0..4 {
            h.jobs
                .script(JobKind::Activation, JobState::Failed, JobOutput::None);
        }
        let [_first] = h.tick().try_into().unwrap();
        let [second] = h.tick().try_into().unwrap();
        h.store.resolve_topic(root, "yardd", Some("done")).unwrap();
        assert!(h.tick().is_empty());
        assert_eq!(h.row(second).end_reason, Some(EndReason::Failed));
        assert!(h.alerts().iter().all(|alert| !alert.contains("twice")));

        h.post("surveyor", ROLE, PostKind::Post, None);
        h.tick();
        h.tick();
        h.tick();
        let [alert] = h.alerts().try_into().unwrap();
        assert!(alert.contains("twice"), "{alert}");
    }

    impl Harness {
        /// Script `n` failed activation jobs.
        fn fail(&self, n: usize) {
            for _ in 0..n {
                self.jobs
                    .script(JobKind::Activation, JobState::Failed, JobOutput::None);
            }
        }

        /// The open "failed twice" alert keys.
        fn failed_keys(&self) -> Vec<String> {
            self.store
                .open_alert_keys(crate::store::alerts::AlertKind::ActivationFailed)
                .unwrap()
        }
    }

    /// D-1075-1: a park released while its activation runs raises no
    /// alert on its second failure; an open one does.
    #[test]
    fn a_park_released_before_the_second_failure_raises_no_alert() {
        let h = harness("");
        let t1 = ticket(&h.store, "one", &[]).id;
        let t2 = ticket(&h.store, "two", &[]).id;
        h.fail(4);
        h.park(t1);
        h.tick();
        h.tick();
        h.tick();
        assert_eq!(h.failed_keys().len(), 1);
        h.park(t2);
        h.tick();
        h.tick();
        h.store.append_event(t2, "unparked", &json!({})).unwrap();
        h.tick();
        assert_eq!(h.failed_keys().len(), 1);
    }

    /// D-1075-1: a post the role answered raises no alert on a second
    /// failure, and restarts nothing.
    #[test]
    fn a_post_answered_before_the_failure_raises_no_alert_and_restarts_nothing() {
        let h = harness("");
        let root = h.post("surveyor", ROLE, PostKind::Post, None);
        h.fail(2);
        let [first] = h.tick().try_into().unwrap();
        h.post(ROLE, "", PostKind::Post, Some(root));
        h.tick();
        assert_eq!(h.row(first).end_reason, Some(EndReason::Failed));
        assert!(h.failed_keys().is_empty());
        assert_eq!(h.rows().len(), 1);
    }

    /// D-1075-1: a ticket closed while the first activation runs gets no
    /// restart when it fails.
    #[test]
    fn a_ticket_closed_during_the_first_failure_restarts_nothing() {
        let h = harness("");
        let t1 = ticket(&h.store, "one", &[]).id;
        h.fail(1);
        h.park(t1);
        let [first] = h.tick().try_into().unwrap();
        h.store.close_ticket(t1).unwrap();
        h.tick();
        assert_eq!(h.row(first).end_reason, Some(EndReason::Failed));
        assert_eq!(h.rows().len(), 1);
        assert!(h.failed_keys().is_empty());
    }

    /// D-1075-1, 1 and 2: after the alert ends, closed by its role's topic
    /// or by the owner's card, one new failure raises nothing and two raise
    /// exactly one more.
    #[test]
    fn a_resolved_alert_restarts_the_count() {
        for role_closes in [true, false] {
            let h = harness("");
            // With its role present the alert goes to it; with none, to
            // the owner's card.
            if role_closes {
                h.store.waiter_opened("switchyard", None).unwrap();
            }
            let t1 = ticket(&h.store, "one", &[]).id;
            h.fail(6);
            h.park(t1);
            h.tick();
            h.tick();
            h.tick();
            let [key] = h.failed_keys().try_into().unwrap();
            match role_closes {
                true => {
                    let filter = PostFilter {
                        addressee: "switchyard",
                        after: 0,
                        kind: Some(PostKind::Alert),
                        open_questions: false,
                    };
                    let [alert] = h.store.read_posts(&filter).unwrap().try_into().unwrap();
                    h.store
                        .resolve_topic(alert.id, "switchyard", Some("seen"))
                        .unwrap();
                }
                false => {
                    h.store.end_alerts(&key, "closed").unwrap();
                }
            }
            assert!(h.failed_keys().is_empty(), "{key}");
            // One new failure raises nothing yet; its retry's makes one.
            h.store.append_event(t1, "unparked", &json!({})).unwrap();
            h.park(t1);
            h.tick();
            h.tick();
            assert!(h.failed_keys().is_empty());
            h.tick();
            assert_eq!(h.failed_keys().len(), 1);
        }
    }

    impl Harness {
        /// A commitment of the role on `ticket`, fired at once by a merge.
        fn fire(&self, ticket: TicketId) -> i64 {
            let id = self
                .store
                .add_commitment(ROLE, &format!("ticket:{ticket}:merged"), "follow up", 30)
                .unwrap()
                .id;
            self.store
                .append_event(ticket, "merge.done", &json!({}))
                .unwrap();
            id
        }

        /// Run a fired activation through its failure and its retry's.
        fn fail_twice(&self) {
            self.tick();
            self.tick();
            self.tick();
        }
    }

    /// D-1075-1: a commitment done or dropped before its activation fails
    /// a second time raises no alert; an open one does.
    #[test]
    fn a_commitment_done_or_dropped_before_the_second_failure_raises_no_alert() {
        use crate::store::CommitmentState::{Done, Dropped};
        for state in [Some(Done), Some(Dropped), None] {
            let h = harness("");
            let t1 = ticket(&h.store, "one", &[]).id;
            h.fail(2);
            let commitment = h.fire(t1);
            h.tick();
            h.tick();
            if let Some(state) = state {
                h.store
                    .close_commitment(commitment, state, Some("done with it"))
                    .unwrap();
            }
            h.tick();
            let want = usize::from(state.is_none());
            assert_eq!(h.failed_keys().len(), want, "{state:?}");
        }
    }

    /// D-1075-1, 3: failures of commitments on one ticket share a key, and
    /// another ticket's is its own.
    #[test]
    fn commitments_on_one_ticket_share_a_failed_alert_key() {
        let h = harness("");
        let (t1, t2) = (
            ticket(&h.store, "one", &[]).id,
            ticket(&h.store, "two", &[]).id,
        );
        h.fail(6);
        h.fire(t1);
        h.fail_twice();
        assert_eq!(h.failed_keys().len(), 1);
        h.fire(t1);
        h.fail_twice();
        assert_eq!(h.failed_keys().len(), 1);
        h.fire(t2);
        h.fail_twice();
        assert_eq!(h.failed_keys().len(), 2);
    }

    /// D-1075-2, 4969: a post the role answers while its retry runs raises no
    /// alert when that retry fails; an unanswered one still does.
    #[test]
    fn a_post_answered_while_the_retry_runs_raises_no_alert_when_it_fails() {
        for answered in [true, false] {
            let h = harness("");
            let root = h.post("surveyor", ROLE, PostKind::Post, None);
            h.fail(2);
            h.jobs.hold(true);
            h.tick();
            h.jobs.hold(false);
            let [retry] = h.tick().try_into().unwrap();
            h.jobs.hold(true);
            if answered {
                h.post(ROLE, "", PostKind::Post, Some(root));
            }
            h.jobs.hold(false);
            h.tick();
            assert_eq!(h.row(retry).end_reason, Some(EndReason::Failed));
            assert_eq!(h.failed_keys().len(), usize::from(!answered), "{answered}");
            assert_eq!(h.rows().len(), 2, "{answered}");
        }
    }

    /// D-1075-2, 4970: wake_on matches and a commitment on one ticket share
    /// one key per role; another role or ticket has its own.
    #[test]
    fn wake_matches_and_commitments_share_a_key_per_role_and_ticket() {
        let wake = "wake_on = [\"ticket:*:merged\"]\n";
        let h = harness(&format!(
            "{wake}[roles.surveyor]\ncharter = {{CHARTER}}\n\
             model = {{ model = \"model-a\", effort = \"medium\", family = \"family-a\" }}\n\
             max_tokens_per_day = 100000000\n{wake}"
        ));
        let (t1, t2) = (
            ticket(&h.store, "one", &[]).id,
            ticket(&h.store, "two", &[]).id,
        );
        let drain = || {
            for _ in 0..8 {
                h.tick();
            }
        };
        let keys = |role: &str, t: TicketId| {
            h.failed_keys()
                .iter()
                .filter(|key| **key == format!("activation-failed {role} ticket:{t}"))
                .count()
        };
        // One wake match for each role: two keys, one each.
        h.fail(4);
        h.store.append_event(t1, "merge.done", &json!({})).unwrap();
        drain();
        assert_eq!(h.failed_keys().len(), 2);
        assert_eq!((keys(ROLE, t1), keys("surveyor", t1)), (1, 1));
        // A commitment and another wake match on t1 fail on the same keys.
        h.fail(6);
        h.fire(t1);
        drain();
        assert_eq!(h.failed_keys().len(), 2);
        // Another ticket is its own key for each role.
        h.fail(4);
        h.store.append_event(t2, "merge.done", &json!({})).unwrap();
        drain();
        assert_eq!(h.failed_keys().len(), 4);
        assert_eq!((keys(ROLE, t2), keys("surveyor", t2)), (1, 1));
    }

    /// D-1075-1, 2: after the alert ends, two new failures on the same key
    /// raise it once more, and one raises nothing; whether its role closed
    /// the topic or yardd ended it.
    #[test]
    fn a_resolved_alert_is_raised_again_on_the_same_key_by_two_new_failures() {
        for role_closes in [true, false] {
            let h = harness("");
            if role_closes {
                h.store.waiter_opened("switchyard", None).unwrap();
            }
            let t1 = ticket(&h.store, "one", &[]).id;
            h.fail(6);
            h.fire(t1);
            h.fail_twice();
            let [key] = h.failed_keys().try_into().unwrap();
            match role_closes {
                true => {
                    let filter = PostFilter {
                        addressee: "switchyard",
                        after: 0,
                        kind: Some(PostKind::Alert),
                        open_questions: false,
                    };
                    let [alert] = h.store.read_posts(&filter).unwrap().try_into().unwrap();
                    h.store
                        .resolve_topic(alert.id, "switchyard", Some("seen"))
                        .unwrap();
                }
                false => {
                    h.store.end_alerts(&key, "closed").unwrap();
                }
            }
            assert!(h.failed_keys().is_empty());
            h.fire(t1);
            h.tick();
            h.tick();
            assert!(h.failed_keys().is_empty());
            h.tick();
            assert_eq!(h.failed_keys(), vec![key]);
        }
    }

    /// D-1075-1: a new event that came while the retry ran starts nothing
    /// when the ticket closed meanwhile.
    #[test]
    fn a_ticket_closed_while_the_retry_ran_with_a_new_event_starts_no_follow_up() {
        let h = harness("");
        let t1 = ticket(&h.store, "one", &[]).id;
        h.park(t1);
        h.fail(2);
        h.jobs.hold(true);
        h.tick();
        h.jobs.hold(false);
        let [retry] = h.tick().try_into().unwrap();
        h.jobs.hold(true);
        // A park moved to the role comes while its retry runs: the live
        // activation on the same park subject is marked to run again.
        h.store
            .append_event(t1, "park.moved", &json!({ "to": ROLE }))
            .unwrap();
        assert!(h.row(retry).again);
        h.store.close_ticket(t1).unwrap();
        h.jobs.hold(false);
        assert!(h.tick().is_empty());
        assert_eq!(h.row(retry).end_reason, Some(EndReason::Failed));
        assert_eq!(h.rows().len(), 2);
        assert!(h.failed_keys().is_empty());
    }

    #[test]
    fn a_failed_job_ends_failed_and_a_topic_the_other_side_owes_ends_waiting() {
        let h = harness("");
        let root = h.post("surveyor", ROLE, PostKind::Post, None);
        h.jobs
            .script(JobKind::Activation, JobState::Failed, JobOutput::None);
        let [first] = h.tick().try_into().unwrap();
        let [second] = h.tick().try_into().unwrap();
        assert_eq!(h.row(first).end_reason, Some(EndReason::Failed));
        h.post(ROLE, "", PostKind::Post, Some(root));
        h.tick();
        assert_eq!(h.row(second).end_reason, Some(EndReason::Waiting));
        assert!(h.alerts().is_empty());
    }

    impl Harness {
        /// The role's alert to surveyor on `ticket`: a post in no thread.
        fn alert_on(&self, ticket: TicketId) -> i64 {
            let alert = NewPost {
                sender: ROLE.to_string(),
                addressee: Some("surveyor".to_string()),
                kind: PostKind::Alert,
                ticket: Some(ticket),
                reply_to: None,
                body: "The park needs a design ruling".to_string(),
            };
            self.store.new_post(&alert).unwrap().id
        }
    }

    /// D-1071-1, the rehearsal's case: a park activation that alerted
    /// another role and added a commitment, then exited 0 (its `STATUS:
    /// BLOCKED` line is not read), ends `waiting` and is not retried.
    #[test]
    fn a_blocked_park_activation_that_alerted_another_role_and_committed_ends_waiting() {
        let mut h = harness("");
        let t1 = ticket(&h.store, "one", &[]).id;
        h.jobs.hold(true);
        h.jobs.script_text(
            JobKind::Activation,
            JobState::Succeeded,
            JobOutput::None,
            "Alerted surveyor.\nSTATUS: BLOCKED",
        );
        h.park(t1);
        let [id] = h.tick().try_into().unwrap();
        h.writing(Some(id));
        h.alert_on(t1);
        h.store
            .add_commitment(ROLE, &format!("ticket:{t1}:merged"), "check it", 30)
            .unwrap();
        h.writing(None);
        h.jobs.hold(false);
        assert!(h.tick().is_empty());
        assert_eq!(h.row(id).end_reason, Some(EndReason::Waiting));
        assert_eq!(h.rows().len(), 1);
        assert!(h.alerts().iter().all(|alert| !alert.contains("twice")));
    }

    /// D-1071-1: a blocked activation that wrote nothing is `unsettled`,
    /// retried once; one whose write was followed by a post to its role is
    /// too, since what it waited on has come.
    #[test]
    fn a_blocked_activation_with_no_write_or_an_answer_since_ends_unsettled() {
        let mut h = harness("");
        let t1 = ticket(&h.store, "one", &[]).id;
        h.park(t1);
        let [first] = h.tick().try_into().unwrap();
        let [retry] = h.tick().try_into().unwrap();
        assert_eq!(h.row(first).end_reason, Some(EndReason::Unsettled));
        assert_eq!(h.row(retry).retry_of, Some(first));
        h.store.append_event(t1, "unparked", &json!({})).unwrap();
        h.tick();

        let t2 = ticket(&h.store, "two", &[]).id;
        h.jobs.hold(true);
        h.park(t2);
        let [id] = h.tick().try_into().unwrap();
        h.writing(Some(id));
        h.alert_on(t2);
        h.writing(None);
        h.clock.advance(Duration::from_secs(60));
        h.post_on("surveyor", ROLE, t2);
        h.jobs.hold(false);
        h.tick();
        assert_eq!(h.row(id).end_reason, Some(EndReason::Unsettled));
    }

    /// D-1071-1: a commitment alone, about the subject, ends a blocked
    /// activation `waiting`, with no retry.
    #[test]
    fn a_blocked_activation_that_only_committed_ends_waiting() {
        let mut h = harness("");
        let t1 = ticket(&h.store, "one", &[]).id;
        h.jobs.hold(true);
        h.park(t1);
        let [id] = h.tick().try_into().unwrap();
        h.writing(Some(id));
        h.store
            .add_commitment(ROLE, &format!("ticket:{t1}:merged"), "check it", 30)
            .unwrap();
        h.writing(None);
        h.jobs.hold(false);
        assert!(h.tick().is_empty());
        assert_eq!(h.row(id).end_reason, Some(EndReason::Waiting));
        assert_eq!(h.rows().len(), 1);
    }

    /// A post to the role written in the same millisecond after the
    /// activation's own post is an answer that arrived since it.
    #[test]
    fn a_post_to_the_role_in_the_same_millisecond_after_its_write_is_an_answer() {
        let mut h = harness("");
        let t1 = ticket(&h.store, "one", &[]).id;
        h.jobs.hold(true);
        h.park(t1);
        let [id] = h.tick().try_into().unwrap();
        h.writing(Some(id));
        h.alert_on(t1);
        h.writing(None);
        h.post_on("surveyor", ROLE, t1);
        h.jobs.hold(false);
        h.tick();
        assert_eq!(h.row(id).end_reason, Some(EndReason::Unsettled));
    }

    /// The same, when the activation's only write is a commitment.
    #[test]
    fn a_post_to_the_role_in_the_same_millisecond_after_a_commitment_is_an_answer() {
        let mut h = harness("");
        let t1 = ticket(&h.store, "one", &[]).id;
        h.jobs.hold(true);
        h.park(t1);
        let [id] = h.tick().try_into().unwrap();
        h.writing(Some(id));
        h.store
            .add_commitment(ROLE, &format!("ticket:{t1}:merged"), "check it", 30)
            .unwrap();
        h.writing(None);
        h.post_on("surveyor", ROLE, t1);
        h.jobs.hold(false);
        h.tick();
        assert_eq!(h.row(id).end_reason, Some(EndReason::Unsettled));
    }

    /// An activation's text is never read for a status (roles.md section
    /// 3): one that exits 0 with a last line `STATUS: BLOCKED` ends
    /// `settled` when it unparked its ticket, and `unsettled` when it wrote
    /// nothing.
    #[test]
    fn an_activation_ending_status_blocked_ends_by_the_store_alone() {
        let h = harness("");
        let t1 = ticket(&h.store, "one", &[]).id;
        h.jobs.hold(true);
        h.jobs.script_text(
            JobKind::Activation,
            JobState::Succeeded,
            JobOutput::None,
            "Unparked it.\nSTATUS: BLOCKED",
        );
        h.park(t1);
        let [id] = h.tick().try_into().unwrap();
        h.store.append_event(t1, "unparked", &json!({})).unwrap();
        h.jobs.hold(false);
        assert!(h.tick().is_empty());
        assert_eq!(h.row(id).end_reason, Some(EndReason::Settled));

        let t2 = ticket(&h.store, "two", &[]).id;
        h.jobs.script_text(
            JobKind::Activation,
            JobState::Succeeded,
            JobOutput::None,
            "Looked.\nSTATUS: BLOCKED",
        );
        h.park(t2);
        let [id] = h.tick().try_into().unwrap();
        let [retry] = h.tick().try_into().unwrap();
        assert_eq!(h.row(id).end_reason, Some(EndReason::Unsettled));
        assert_eq!(h.row(retry).retry_of, Some(id));
    }

    /// An `unsettled` end is restarted once by resuming the same session
    /// with one line naming the subject and what would settle it; a second
    /// `unsettled` end in a row posts the `activation_failed` alert.
    #[test]
    fn an_unsettled_end_resumes_its_session_once_with_one_line_then_alerts() {
        let h = harness("");
        h.jobs.resumable();
        let t1 = ticket(&h.store, "one", &[]).id;
        h.park(t1);
        let [first] = h.tick().try_into().unwrap();
        let [retry] = h.tick().try_into().unwrap();
        assert_eq!(h.row(first).end_reason, Some(EndReason::Unsettled));
        let [(from, prompt)] = h.jobs.resumed().try_into().unwrap();
        assert_eq!(Some(from.0), h.row(first).handle);
        assert_eq!(
            prompt,
            format!("{t1}'s park is still open: unpark it, answer it, or post why you can't.")
        );
        let row = h.row(retry);
        assert_eq!(
            (row.retry_of, row.resumes, row.resumed),
            (Some(first), Some(first), true)
        );
        assert!(h.alerts().is_empty());
        assert!(h.tick().is_empty());
        assert_eq!(h.row(retry).end_reason, Some(EndReason::Unsettled));
        assert_eq!(h.jobs.resumed().len(), 1);
        let [alert] = h.alerts().try_into().unwrap();
        assert!(alert.contains(&format!("A-{retry}")) && alert.contains("twice"));
    }

    /// The one-line resume shows the session nothing new, so its cursor and
    /// fixed-part hash stay as the first activation left them.
    #[test]
    fn an_unsettled_resume_keeps_the_sessions_cursor_and_hash() {
        let h = harness("");
        h.jobs.resumable();
        let t1 = ticket(&h.store, "one", &[]).id;
        h.park(t1);
        let [first] = h.tick().try_into().unwrap();
        let sid = h.row(first).session_id.unwrap();
        let (seq, hash) = {
            let s = h.store.role_session(sid).unwrap();
            (s.shown_seq, s.fixed_hash)
        };
        // A write after the first activation started.
        ticket(&h.store, "two", &[]);
        let [retry] = h.tick().try_into().unwrap();
        assert!(h.row(retry).resumed);
        let s = h.store.role_session(sid).unwrap();
        assert_eq!((s.shown_seq, s.fixed_hash), (seq, hash));
    }

    /// The one-line resume shows no decision, so its decision horizon is the
    /// first activation's, and a decision recorded between them is guarded
    /// until read.
    #[test]
    fn an_unsettled_resume_keeps_the_decision_horizon() {
        let mut h = harness("");
        h.jobs.resumable();
        let t1 = ticket(&h.store, "one", &[]).id;
        h.park(t1);
        let [first] = h.tick().try_into().unwrap();
        let seen = h.store.seen_at_of(first);
        assert!(seen.is_some());
        h.decide(t1, "Cut it.");
        let [retry] = h.tick().try_into().unwrap();
        assert!(h.row(retry).resumed);
        assert_eq!(h.store.seen_at_of(retry), seen);
        // The retry's own decision is refused until it reads the earlier one.
        h.writing(Some(retry));
        let refused =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| h.decide(t1, "Keep it.")));
        assert!(refused.is_err());
    }

    /// F-5122: the resumed process can record a decision as soon as it
    /// runs, so its horizon is the earlier activation's before the resume
    /// is launched, not after.
    #[test]
    fn an_unsettled_resume_has_the_decision_horizon_before_it_launches() {
        let h = harness("");
        h.jobs.resumable();
        let t1 = ticket(&h.store, "one", &[]).id;
        h.park(t1);
        let [first] = h.tick().try_into().unwrap();
        let seen = h.store.seen_at_of(first);
        h.decide(t1, "Cut it.");
        h.jobs.on_resume(|| panic!("launching"));
        let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| h.tick()));
        assert!(stopped.is_err());
        let retry = h.rows().into_iter().find(|row| row.retry_of == Some(first));
        assert_eq!(h.store.seen_at_of(retry.unwrap().id), seen);
    }

    /// F-5122: a resume that does not launch starts fresh with the horizon
    /// a fresh start has, not the earlier activation's.
    #[test]
    fn a_refused_one_line_resume_starts_fresh_with_its_own_horizon() {
        let h = harness("");
        h.jobs.resumable();
        let t1 = ticket(&h.store, "one", &[]).id;
        h.park(t1);
        let [first] = h.tick().try_into().unwrap();
        let seen = h.store.seen_at_of(first);
        h.decide(t1, "Cut it.");
        h.jobs.refuse_resumes();
        let [fresh] = h.tick().try_into().unwrap();
        assert!(!h.row(fresh).resumed);
        assert_ne!(h.store.seen_at_of(fresh), seen);
    }

    /// The resume of an `unsettled` end that fails after it launched starts
    /// fresh, as a failed resume does; that fresh start's failure is the
    /// second in a row.
    #[test]
    fn a_failed_resume_of_an_unsettled_end_starts_fresh_once() {
        let h = harness("");
        h.jobs.resumable();
        let t1 = ticket(&h.store, "one", &[]).id;
        h.park(t1);
        let [first] = h.tick().try_into().unwrap();
        h.jobs
            .script(JobKind::Activation, JobState::Failed, JobOutput::None);
        h.jobs
            .script(JobKind::Activation, JobState::Failed, JobOutput::None);
        let [resumed] = h.tick().try_into().unwrap();
        assert!(h.row(resumed).resumed);
        let [fresh] = h.tick().try_into().unwrap();
        assert_eq!(h.row(resumed).end_reason, Some(EndReason::Failed));
        assert_eq!(h.row(fresh).retry_of, Some(resumed));
        assert!(!h.row(fresh).resumed);
        assert_eq!(h.jobs.resumed().len(), 1);
        assert!(h.alerts().is_empty());
        assert!(h.tick().is_empty());
        assert_eq!(h.row(first).end_reason, Some(EndReason::Unsettled));
        let [alert] = h.alerts().try_into().unwrap();
        assert!(alert.contains(&format!("A-{fresh}")) && alert.contains("twice"));
    }

    /// The fake runner is told the job failed, as a non-zero exit is: the
    /// activation ends `failed` and is retried, whatever it wrote.
    #[test]
    fn a_blocked_environment_activation_ends_failed_and_retries() {
        let mut h = harness("");
        let t1 = ticket(&h.store, "one", &[]).id;
        h.jobs.hold(true);
        h.jobs.script_text(
            JobKind::Activation,
            JobState::Failed,
            JobOutput::None,
            "BLOCKED: environment: the disk is full",
        );
        h.park(t1);
        let [id] = h.tick().try_into().unwrap();
        h.writing(Some(id));
        h.post_on(ROLE, "surveyor", t1);
        h.writing(None);
        h.jobs.hold(false);
        let [retry] = h.tick().try_into().unwrap();
        assert_eq!(h.row(id).end_reason, Some(EndReason::Failed));
        assert_eq!(h.row(retry).retry_of, Some(id));
    }

    #[test]
    fn a_reply_to_the_owners_note_ends_waiting_though_nothing_needs_the_owner() {
        let h = harness("");
        let root = h.post("owner", ROLE, PostKind::Post, None);
        h.jobs.hold(true);
        h.tick();
        h.post(ROLE, "", PostKind::Post, Some(root));
        h.jobs.hold(false);
        h.tick();
        // The owner's reply starts the role on the topic.
        h.post("owner", "", PostKind::Post, Some(root));
        h.jobs.hold(true);
        let [id] = h.tick().try_into().unwrap();
        assert_eq!(h.row(id).subject, format!("topic:{root}"));
        h.post(ROLE, "", PostKind::Post, Some(root));
        assert!(h.store.topic(root).unwrap().needs("owner").is_none());
        h.jobs.hold(false);
        assert!(h.tick().is_empty());
        assert_eq!(h.row(id).end_reason, Some(EndReason::Waiting));
        assert!(h.alerts().is_empty());
    }

    #[test]
    fn a_reply_to_the_owner_still_ends_waiting_after_another_role_posts_to_all() {
        let h = harness("");
        let root = h.post("owner", ROLE, PostKind::Post, None);
        h.jobs.hold(true);
        h.tick();
        h.post(ROLE, "", PostKind::Post, Some(root));
        h.jobs.hold(false);
        h.tick();
        // The owner's reply starts the role on the topic.
        h.post("owner", "", PostKind::Post, Some(root));
        h.jobs.hold(true);
        let [id] = h.tick().try_into().unwrap();
        assert_eq!(h.row(id).subject, format!("topic:{root}"));
        // The role replies and tags a second role in.
        let reply = NewPost {
            sender: ROLE.to_string(),
            addressee: None,
            kind: PostKind::Post,
            ticket: None,
            reply_to: Some(root),
            body: "hello".to_string(),
        };
        h.store
            .new_post_tagged(&reply, &["surveyor".to_string()])
            .unwrap();
        // The second role answers all before the first activation exits.
        h.post("surveyor", "", PostKind::Post, Some(root));
        let topic = h.store.topic(root).unwrap();
        assert!(topic.waiting_on(ROLE).is_none());
        h.jobs.hold(false);
        h.tick();
        assert_eq!(h.row(id).end_reason, Some(EndReason::Waiting));
        assert!(h.alerts().is_empty());
    }

    #[test]
    fn activation_max_minutes_stops_the_job_as_timeout() {
        let h = harness("activation_max_minutes = 10");
        h.jobs.hold(true);
        h.post("surveyor", ROLE, PostKind::Post, None);
        let [id] = h.tick().try_into().unwrap();
        h.clock.advance(Duration::from_secs(9 * 60));
        h.tick();
        assert_eq!(h.row(id).state, ActivationState::Running);
        h.clock.advance(Duration::from_secs(60));
        let [restart] = h.tick().try_into().unwrap();
        assert_eq!(h.row(id).end_reason, Some(EndReason::Timeout));
        assert_eq!(h.jobs.stopped(), vec![h.row(id).job_key()]);
        assert_eq!(h.row(restart).retry_of, Some(id));
    }

    #[test]
    fn stop_ends_it_stopped_with_no_restart_and_a_later_event_starts_one() {
        let h = harness("");
        h.jobs.hold(true);
        let root = h.post("surveyor", ROLE, PostKind::Post, None);
        let [id] = h.tick().try_into().unwrap();
        h.store.stop_activation(id).unwrap();
        assert!(h.tick().is_empty());
        let row = h.row(id);
        assert_eq!(row.end_reason, Some(EndReason::Stopped));
        assert_eq!(h.jobs.stopped(), vec![row.job_key()]);
        assert!(h.alerts().is_empty());
        assert_eq!(h.rows().len(), 1);
        h.post("surveyor", "", PostKind::Post, Some(root));
        let [next] = h.rows()[1..].to_vec().try_into().unwrap();
        assert_eq!(
            (next.subject, next.retry_of),
            (format!("topic:{root}"), None)
        );
    }

    #[test]
    fn the_cap_holds_at_the_sum_counting_no_usage_as_zero() {
        let h = harness("max_tokens_per_day = 100");
        h.jobs.use_tokens(None);
        h.post("surveyor", ROLE, PostKind::Post, None);
        let [first] = h.tick().try_into().unwrap();
        h.store.stop_activation(first).unwrap();
        h.tick();
        let row = h.row(first);
        // Unknown is not zero in the row, and so not in the JSON that
        // `yard activation list` and `show` print from it; the cap counts it
        // as zero.
        assert_eq!((row.tokens, row.usage.as_deref()), (None, Some("unknown")));
        let json = serde_json::to_value(&row).unwrap();
        assert_eq!(json["usage"], "unknown");
        assert!(json["tokens"].is_null(), "{json}");
        assert_eq!(h.store.activation_tokens_today(ROLE).unwrap(), 0);
        h.jobs.use_tokens(Some(100));
        h.post("switchyard", ROLE, PostKind::Post, None);
        let [second] = h.tick().try_into().unwrap();
        h.store.stop_activation(second).unwrap();
        h.tick();
        assert_eq!(h.row(second).tokens, Some(100));
        assert_eq!(h.store.activation_tokens_today(ROLE).unwrap(), 100);
        let held = h.post("surveyor", ROLE, PostKind::Post, None);
        assert!(h.tick().is_empty());
        let [last] = h.rows()[2..].to_vec().try_into().unwrap();
        assert_eq!(
            (last.subject, last.state),
            (format!("topic:{held}"), ActivationState::Queued)
        );
        let [alert] = h.alerts().try_into().unwrap();
        assert!(alert.contains("100 tokens") && alert.contains("max_tokens_per_day of 100"));
    }

    #[test]
    fn the_day_turning_releases_held_starts_and_the_owner_is_alerted_once() {
        // No self-improvement run takes a start when the day turns.
        let h = harness("max_tokens_per_day = 100\nmax_parallel = 4\nimprove_every_hours = 0");
        h.post("surveyor", ROLE, PostKind::Post, None);
        let [first] = h.tick().try_into().unwrap();
        h.store.stop_activation(first).unwrap();
        h.tick();
        let (t1, t2) = (
            ticket(&h.store, "one", &[]).id,
            ticket(&h.store, "two", &[]).id,
        );
        h.park(t1);
        h.store.append_event(t1, "unparked", &json!({})).unwrap();
        h.park(t1);
        h.park(t2);
        assert!(h.tick().is_empty());
        assert!(h.tick().is_empty());
        assert_eq!(h.alerts().len(), 1, "one alert for three held starts");
        // The owner's own note is never held.
        let note = h.post("owner", ROLE, PostKind::Post, None);
        let [started] = h.tick().try_into().unwrap();
        assert_eq!(h.row(started).subject, format!("post:{note}"));
        h.post(ROLE, "", PostKind::Post, Some(note));
        assert!(h.tick().is_empty());
        assert_eq!(h.row(started).end_reason, Some(EndReason::Settled));
        h.jobs.use_tokens(Some(10));
        // The card stays open while the day lasts, and closes once it turns.
        let root = |h: &Harness| {
            let filter = PostFilter {
                addressee: "owner",
                after: 0,
                kind: Some(PostKind::Alert),
                open_questions: false,
            };
            h.store.read_posts(&filter).unwrap()[0].id
        };
        let card = root(&h);
        h.store.close_token_caps().unwrap();
        assert!(h.store.topic(card).unwrap().open);
        h.clock.advance(DAY);
        h.store.close_token_caps().unwrap();
        let topic = h.store.topic(card).unwrap();
        assert!(!topic.open);
        assert_eq!(
            topic.replies.last().unwrap().body,
            format!(
                "A new day began: {} may work again",
                crate::store::cards::cap(ROLE)
            )
        );
        let parks: Vec<Activation> = h
            .rows()
            .into_iter()
            .filter(|row| row.subject.starts_with("park:"))
            .collect();
        // Queued order, one at a time per ticket.
        assert_eq!(h.tick(), vec![parks[0].id, parks[2].id]);
        assert_eq!(h.tick()[0], parks[1].id);
    }

    /// Roles ticket R8: when the day turns the role's self-improvement run
    /// starts on its own brief, and settles only by posting its report.
    #[test]
    fn the_improve_run_starts_each_day_and_settles_by_its_report() {
        let h = harness("");
        h.post("surveyor", ROLE, PostKind::Post, None);
        let [first] = h.tick().try_into().unwrap();
        h.tick();
        assert!(h.row(first).end_reason.is_some());
        h.jobs.hold(true);
        h.clock.advance(DAY);
        let [run] = h.tick().try_into().unwrap();
        let row = h.row(run);
        assert_eq!(row.subject, "improve");
        let brief = h.jobs.started().last().unwrap().brief.clone();
        assert!(
            brief.starts_with("<yard-fixed>\n## How a self-improvement run works"),
            "{brief}"
        );
        assert!(
            brief.contains("## The last run's report\n\nNo earlier report."),
            "{brief}"
        );
        assert_eq!(row.brief_bytes, Some(brief.len() as i64));
        // A clean exit with no report is unsettled, and its session is
        // resumed once with one line (D-1074-1).
        h.jobs.resumable();
        h.jobs.hold(false);
        let [next] = h.tick().try_into().unwrap();
        assert_eq!(h.row(run).end_reason, Some(EndReason::Unsettled));
        assert_eq!(h.row(next).retry_of, Some(run));
        assert!(h.row(next).resumed);
        let [(_, prompt)] = h.jobs.resumed().try_into().unwrap();
        assert_eq!(
            prompt,
            "Your improve report is not written yet: write it with the command your brief \
             names, or post why you can't."
        );
        // The restart posts its report, and settles.
        let report = NewPost {
            sender: ROLE.to_string(),
            addressee: Some(ROLE.to_string()),
            kind: PostKind::Post,
            ticket: None,
            reply_to: None,
            body: "Wrote nothing.".to_string(),
        };
        // Stamped with the activation, as a post its token writes is.
        let id = h.store.new_post(&report).unwrap().id;
        crate::store::testing::execute(
            &h.store,
            "UPDATE posts SET activation = ?1 WHERE id = ?2",
            [next, id],
        );
        h.tick();
        assert_eq!(h.row(next).end_reason, Some(EndReason::Settled));
    }

    /// A run that posts its report and then fails is `failed`, and so is
    /// not the last run: the next period does not start after it.
    #[test]
    fn an_improve_run_that_reports_and_then_fails_ends_failed() {
        let h = harness("");
        h.post("surveyor", ROLE, PostKind::Post, None);
        h.tick();
        h.tick();
        h.jobs
            .script(JobKind::Activation, JobState::Failed, JobOutput::None);
        h.clock.advance(DAY);
        let [run] = h.tick().try_into().unwrap();
        assert_eq!(h.row(run).subject, "improve");
        let report = NewPost {
            sender: ROLE.to_string(),
            addressee: Some(ROLE.to_string()),
            kind: PostKind::Post,
            ticket: None,
            reply_to: None,
            body: "Half done.".to_string(),
        };
        let id = h.store.new_post(&report).unwrap().id;
        crate::store::testing::execute(
            &h.store,
            "UPDATE posts SET activation = ?1 WHERE id = ?2",
            [run, id],
        );
        h.tick();
        assert_eq!(h.row(run).end_reason, Some(EndReason::Failed));
        assert!(h.store.improve_period(ROLE).unwrap().report.is_none());
    }

    #[test]
    fn a_park_starts_one_activation_and_a_reply_in_its_topic_starts_no_second() {
        let h = harness("");
        h.jobs.hold(true);
        let t1 = ticket(&h.store, "one", &[]).id;
        let seq = h.park(t1);
        let [row] = h.rows().try_into().unwrap();
        assert_eq!(row.subject, format!("park:{seq}"));
        h.tick();
        let topic = h.store.old_park_root(t1).unwrap();
        h.post("owner", "", PostKind::Post, Some(topic));
        h.post(ROLE, "", PostKind::Post, Some(topic));
        let [row] = h.rows().try_into().unwrap();
        assert!(waits_to_be_sent(&h.store, &row), "{row:?}");
        // It ends unsettled with the park still there: one restart.
        h.jobs.hold(false);
        let [restart] = h.tick().try_into().unwrap();
        assert_eq!(h.row(restart).subject, format!("park:{seq}"));
    }

    #[test]
    fn a_wake_on_match_settles_on_a_clean_exit_and_retries_a_crash_once() {
        let h = harness("wake_on = [\"ticket:*:merged\"]");
        let t1 = ticket(&h.store, "one", &[]).id;
        let merged = h
            .store
            .append_event(t1, "merge.done", &json!({}))
            .unwrap()
            .seq;
        let [row] = h.rows().try_into().unwrap();
        assert_eq!(
            (row.subject, row.ticket),
            (format!("due:E-{merged}"), Some(t1))
        );
        h.tick();
        h.tick();
        assert_eq!(h.row(row.id).end_reason, Some(EndReason::Settled));
        let t2 = ticket(&h.store, "two", &[]).id;
        h.store.append_event(t2, "merge.done", &json!({})).unwrap();
        h.jobs
            .script(JobKind::Activation, JobState::Failed, JobOutput::None);
        h.jobs
            .script(JobKind::Activation, JobState::Failed, JobOutput::None);
        let [crashed] = h.tick().try_into().unwrap();
        let [retry] = h.tick().try_into().unwrap();
        assert_eq!(h.row(crashed).end_reason, Some(EndReason::Unsettled));
        h.tick();
        assert_eq!(h.row(retry).end_reason, Some(EndReason::Unsettled));
        assert_eq!(h.alerts().len(), 1);
    }

    #[test]
    fn a_new_ticket_wakes_a_role_with_ticket_new() {
        let h = harness("wake_on = [\"ticket:*:new\"]");
        let t1 = ticket(&h.store, "one", &[]).id;
        let [row] = h.rows().try_into().unwrap();
        assert_eq!(row.subject, format!("due:t-{}", t1.0));
        let [id] = h.tick().try_into().unwrap();
        assert!(h.jobs.started()[0].brief.contains("What woke you"));
        assert_eq!(id, row.id);
    }

    #[test]
    fn a_fired_commitment_starts_a_due_activation() {
        let h = harness("");
        let t1 = ticket(&h.store, "one", &[]).id;
        let commitment = h
            .store
            .add_commitment(
                ROLE,
                &format!("ticket:{t1}:merged"),
                "file the follow-up",
                30,
            )
            .unwrap();
        h.store.append_event(t1, "merge.done", &json!({})).unwrap();
        let [row] = h.rows().try_into().unwrap();
        assert_eq!(
            (row.subject, row.ticket),
            (format!("due:{}", commitment.id), Some(t1))
        );
        h.tick();
        h.store
            .close_commitment(
                commitment.id,
                crate::store::CommitmentState::Done,
                Some("filed"),
            )
            .unwrap();
        h.tick();
        assert_eq!(h.row(row.id).end_reason, Some(EndReason::Settled));
    }

    /// A fire of a repeating commitment settles on a clean exit, fails on a
    /// failed job, leaves the commitment open, and its tokens add up.
    #[test]
    fn a_repeating_fire_settles_on_a_clean_exit_and_counts_its_tokens() {
        let h = harness("");
        h.jobs.use_usage(crate::ports::job_runner::Usage {
            input_tokens: Some(10),
            output_tokens: Some(2),
            cache_read_tokens: Some(100),
            cache_write_tokens: Some(20),
            ..Default::default()
        });
        let commitment = h
            .store
            .add_repeating_commitment(ROLE, "ticket:*:merged", "read the diff", 30, Some(1))
            .unwrap();
        let t1 = ticket(&h.store, "one", &[]).id;
        h.store.append_event(t1, "merge.done", &json!({})).unwrap();
        let [first] = h.tick().try_into().unwrap();
        h.tick();
        assert_eq!(h.row(first).end_reason, Some(EndReason::Settled));
        assert!(h.row(first).subject.starts_with("due:F-"));

        let t2 = ticket(&h.store, "two", &[]).id;
        h.store.append_event(t2, "merge.done", &json!({})).unwrap();
        h.jobs
            .script(JobKind::Activation, JobState::Failed, JobOutput::None);
        let [second] = h.tick().try_into().unwrap();
        h.tick();
        assert_eq!(h.row(second).end_reason, Some(EndReason::Failed));

        let open = h.store.commitment(commitment.id).unwrap();
        assert_eq!(open.state, crate::store::CommitmentState::Open);
        assert_eq!(open.fires, 2);
        assert_eq!(h.store.commitment_tokens(&open).unwrap(), 2 * 132);
    }

    /// Two matches of one repeating trigger before the role starts are two
    /// activations: each keeps its ticket and its match, and a brief asks for
    /// no `done`, which is refused for a repeating commitment.
    #[test]
    fn two_matches_of_a_repeating_trigger_before_it_starts_are_two_activations() {
        let h = harness("");
        h.jobs.use_usage(crate::ports::job_runner::Usage {
            input_tokens: Some(10),
            output_tokens: Some(2),
            cache_read_tokens: Some(100),
            cache_write_tokens: Some(20),
            ..Default::default()
        });
        let commitment = h
            .store
            .add_repeating_commitment(ROLE, "ticket:*:new", "read the ticket", 30, Some(1))
            .unwrap();
        let t1 = ticket(&h.store, "one", &[]).id;
        let t2 = ticket(&h.store, "two", &[]).id;
        let [first, second]: [_; 2] = h.rows().try_into().unwrap();
        assert_ne!(first.subject, second.subject);
        assert_eq!((first.ticket, second.ticket), (Some(t1), Some(t2)));
        h.tick();
        h.tick();
        let started = h.jobs.started();
        assert_eq!(started.len(), 2);
        for (job, ticket) in started.iter().zip([t1, t2]) {
            assert!(
                job.brief.contains(&format!("new ticket: {ticket}")),
                "{}",
                job.brief
            );
            assert!(
                !job.brief
                    .contains(&format!("yard commitment done C-{}", commitment.id))
            );
            assert!(job.brief.contains("`yard commitment done` is refused"));
        }
        let open = h.store.commitment(commitment.id).unwrap();
        assert_eq!(h.store.commitment_tokens(&open).unwrap(), 2 * 132);
    }

    /// An `every:` fire has no match; its brief also asks for no `done`.
    #[test]
    fn an_every_fire_brief_does_not_ask_for_done() {
        let h = harness("");
        let commitment = h
            .store
            .add_repeating_commitment(ROLE, "every:1h", "look at the queue", 30, Some(1))
            .unwrap();
        h.clock.advance(Duration::from_secs(3_600));
        h.store.fire_due().unwrap();
        h.tick();
        let brief = &h.jobs.started()[0].brief;
        assert!(!brief.contains(&format!("yard commitment done C-{}", commitment.id)));
        assert!(
            brief.contains("`yard commitment done` is refused"),
            "{brief}"
        );
    }

    #[test]
    fn a_reply_in_an_attached_topic_starts_nothing_until_the_heartbeat_is_stale() {
        let h = harness("attach_stale_secs = 60");
        let root = h.post("owner", "surveyor", PostKind::Post, None);
        h.store.attach_topic(root, ROLE).unwrap();
        let tagged = h.store.new_post_tagged(
            &NewPost {
                sender: "owner".to_string(),
                addressee: None,
                kind: PostKind::Post,
                ticket: None,
                reply_to: Some(root),
                body: "over to you".to_string(),
            },
            &[ROLE.to_string()],
        );
        tagged.unwrap();
        assert!(h.rows().is_empty());
        let refused = h.store.attach_topic(root, "switchyard").unwrap_err();
        assert!(refused.to_string().contains(ROLE));
        h.clock.advance(Duration::from_secs(61));
        h.post("owner", "", PostKind::Post, Some(root));
        let [row] = h.rows().try_into().unwrap();
        assert_eq!(row.subject, format!("topic:{root}"));
    }

    #[test]
    fn a_returning_park_carries_the_earlier_activations_and_keeps_the_stable_part() {
        let h = harness("");
        let t1 = ticket(&h.store, "one", &[]).id;
        let long = "x".repeat(2_000);
        for text in ["first final text", long.as_str()] {
            h.jobs.script_text(
                JobKind::Activation,
                JobState::Succeeded,
                JobOutput::None,
                text,
            );
            h.park(t1);
            let [id] = h.tick().try_into().unwrap();
            h.store.stop_activation(id).unwrap();
            h.tick();
            h.store.append_event(t1, "unparked", &json!({})).unwrap();
        }
        let earlier: Vec<i64> = h.rows().iter().map(|row| row.id).collect();
        h.park(t1);
        let [id] = h.tick().try_into().unwrap();
        let brief = &h.jobs.started()[2].brief;
        for earlier in &earlier {
            assert!(brief.contains(&format!("- A-{earlier} (park:")), "{brief}");
        }
        let newest = format!("A-{}'s final text:\n", earlier[1]);
        let at = brief.find(&newest).unwrap() + newest.len();
        let shown = brief[at..].split("\n\n").next().unwrap();
        assert!(shown.len() <= 1_500 && shown.starts_with("xxx"), "{shown}");
        assert!(!brief.contains("first final text"));
        let rows: Vec<Activation> = [earlier[0], id].map(|id| h.row(id)).to_vec();
        assert_eq!(rows[0].stable_hash, rows[1].stable_hash);
        assert_eq!(rows[0].stable_bytes, rows[1].stable_bytes);
    }

    #[test]
    fn a_reply_five_hours_after_a_waiting_end_resumes_that_session_with_the_posts_since() {
        let h = harness("");
        h.jobs.resumable();
        let root = h.post("surveyor", ROLE, PostKind::Post, None);
        h.jobs.hold(true);
        let [first] = h.tick().try_into().unwrap();
        h.post(ROLE, "", PostKind::Post, Some(root));
        h.jobs.hold(false);
        h.tick();
        assert_eq!(h.row(first).end_reason, Some(EndReason::Waiting));
        h.clock.advance(Duration::from_secs(5 * 3600));
        let reply = h.post("surveyor", "", PostKind::Post, Some(root));
        h.jobs.hold(true);
        let [next] = h.tick().try_into().unwrap();
        let [(from, prompt)] = h.jobs.resumed().try_into().unwrap();
        assert_eq!(Some(from.0), h.row(first).handle);
        assert!(prompt.contains("5h 0m ago"), "{prompt}");
        assert!(prompt.contains(&format!("P-{reply}")), "{prompt}");
        let row = h.row(next);
        assert_eq!((row.resumes, row.resumed), (Some(first), true));
    }

    #[test]
    fn a_reply_whose_job_cannot_be_resumed_starts_fresh_with_the_earlier_final_text() {
        let h = harness("");
        let root = h.post("surveyor", ROLE, PostKind::Post, None);
        h.jobs.hold(true);
        h.jobs.script_text(
            JobKind::Activation,
            JobState::Succeeded,
            JobOutput::None,
            "asked surveyor which repo",
        );
        let [first] = h.tick().try_into().unwrap();
        h.post(ROLE, "", PostKind::Post, Some(root));
        h.jobs.hold(false);
        h.tick();
        assert_eq!(h.row(first).end_reason, Some(EndReason::Waiting));
        h.clock.advance(Duration::from_secs(5 * 3600));
        h.post("surveyor", "", PostKind::Post, Some(root));
        h.jobs.hold(true);
        let [next] = h.tick().try_into().unwrap();
        assert!(h.jobs.resumed().is_empty());
        let brief = &h.jobs.started()[1].brief;
        let text = format!("A-{first}'s final text:\nasked surveyor which repo");
        assert!(brief.contains(&text), "{brief}");
        let row = h.row(next);
        assert_eq!((row.resumes, row.resumed), (Some(first), false));
    }

    #[test]
    fn a_ticketless_every_fire_is_its_own_session_and_resumes_nothing() {
        let h = harness("");
        h.jobs.resumable();
        h.store
            .add_repeating_commitment(ROLE, "every:1h", "look at the queue", 30, Some(1))
            .unwrap();
        let mut ids = Vec::new();
        for _ in 0..2 {
            h.clock.advance(Duration::from_secs(3_600));
            h.store.fire_due().unwrap();
            let [id] = h.tick().try_into().unwrap();
            h.tick();
            assert_eq!(h.row(id).end_reason, Some(EndReason::Settled));
            ids.push(id);
        }
        assert!(h.jobs.resumed().is_empty());
        let second = h.row(ids[1]);
        assert_eq!((second.resumes, second.resumed), (None, false));
    }

    #[test]
    fn a_reply_to_an_owners_note_that_cannot_resume_starts_fresh_with_the_notes_final_text() {
        let h = harness("");
        h.jobs.hold(true);
        h.jobs.script_text(
            JobKind::Activation,
            JobState::Succeeded,
            JobOutput::None,
            "asked the owner which repo",
        );
        let root = h.post("owner", ROLE, PostKind::Post, None);
        let [first] = h.tick().try_into().unwrap();
        assert_eq!(h.row(first).subject, format!("post:{root}"));
        h.post(ROLE, "", PostKind::Post, Some(root));
        h.jobs.hold(false);
        h.tick();
        assert_eq!(h.row(first).end_reason, Some(EndReason::Settled));
        h.clock.advance(Duration::from_secs(60));
        h.post("owner", "", PostKind::Post, Some(root));
        h.jobs.hold(true);
        let [next] = h.tick().try_into().unwrap();
        assert_eq!(h.row(next).subject, format!("topic:{root}"));
        assert!(h.jobs.resumed().is_empty());
        let brief = h.jobs.started().last().unwrap().brief.clone();
        let text = format!("A-{first}'s final text:\nasked the owner which repo");
        assert!(brief.contains(&text), "{brief}");
    }

    #[test]
    fn a_post_that_arrived_while_the_session_ran_and_was_never_picked_up_is_in_the_resume_prompt() {
        let h = harness("");
        h.jobs.resumable();
        let root = h.post("surveyor", ROLE, PostKind::Post, None);
        h.jobs.hold(true);
        let [first] = h.tick().try_into().unwrap();
        h.clock.advance(Duration::from_secs(60));
        // Arrives while A-first runs; the role never reads it.
        let during = h.post("surveyor", "", PostKind::Post, Some(root));
        h.clock.advance(Duration::from_secs(60));
        h.post(ROLE, "", PostKind::Post, Some(root));
        h.jobs.hold(false);
        h.tick();
        // The post that waited for A-first to end starts the resume.
        assert_eq!(h.row(first).end_reason, Some(EndReason::Waiting));
        let [(_, prompt)] = h.jobs.resumed().try_into().unwrap();
        assert!(
            crate::brief::shown_posts(&prompt).contains(&during),
            "{prompt}"
        );
    }

    /// harness.md section 2 (H6): a post in the subject of a running
    /// activation is sent to it and starts no second; the next boundary
    /// prompt does not repeat it, and still carries a decision on the
    /// subject's ticket, recorded before that post, that the session was
    /// never shown.
    #[test]
    fn a_post_delivered_mid_run_is_not_repeated_and_an_earlier_unshown_decision_still_is() {
        let h = harness("");
        h.jobs.resumable();
        let t1 = ticket(&h.store, "one", &[]).id;
        let root = h.post_on("surveyor", ROLE, t1);
        h.jobs.hold(true);
        let [first] = h.tick().try_into().unwrap();
        h.clock.advance(Duration::from_secs(60));
        // Outside the subject: not sent, and shown at the next boundary.
        let decision = NewPost {
            sender: "surveyor".to_string(),
            addressee: Some("owner".to_string()),
            kind: PostKind::Decision,
            ticket: Some(t1),
            reply_to: None,
            body: "Use the new crate.".to_string(),
        };
        h.store.new_post(&decision).unwrap();
        h.clock.advance(Duration::from_secs(60));
        let during = h.post("surveyor", "", PostKind::Post, Some(root));
        let key = h.row(first).job_key();
        let [send] = h.store.sends_for(&key).unwrap().try_into().unwrap();
        assert_eq!(send.item, format!("P-{during}"));
        crate::sends::deliver_job(&h.store, &key, &|_, _, _| Ok(harness::Sent::Sent)).unwrap();
        assert_eq!(h.store.sends_for(&key).unwrap()[0].state, "sent");
        assert!(!h.row(first).again);

        // Read in that run: its end starts nothing for it.
        h.post(ROLE, "", PostKind::Post, Some(root));
        h.jobs.hold(false);
        assert!(h.tick().is_empty());
        assert_eq!(h.row(first).end_reason, Some(EndReason::Waiting));
        assert_eq!(h.rows().len(), 1);

        h.clock.advance(Duration::from_secs(60));
        let later = h.post("surveyor", "", PostKind::Post, Some(root));
        h.jobs.hold(true);
        h.tick();
        let [(_, prompt)] = h.jobs.resumed().try_into().unwrap();
        let shown = crate::brief::shown_posts(&prompt);
        assert!(shown.contains(&later), "{prompt}");
        assert!(!shown.contains(&during), "{prompt}");
        assert!(prompt.contains("Use the new crate."), "{prompt}");
    }

    /// A reply in a park's topic delivered to its running activation is not
    /// given again by the subject part a resumed park prompt falls back to.
    #[test]
    fn a_reply_in_a_park_topic_delivered_mid_run_is_not_in_the_resume_prompt() {
        let h = harness("");
        h.jobs.resumable();
        let t1 = ticket(&h.store, "one", &[]).id;
        h.jobs.hold(true);
        h.park(t1);
        let [first] = h.tick().try_into().unwrap();
        let topic = h.store.old_park_root(t1).unwrap();
        let reply = |body: &str| NewPost {
            sender: "owner".to_string(),
            addressee: None,
            kind: PostKind::Post,
            ticket: None,
            reply_to: Some(topic),
            body: body.to_string(),
        };
        h.clock.advance(Duration::from_secs(60));
        h.store.new_post(&reply("DELIVERED-MID-RUN")).unwrap();
        let key = h.row(first).job_key();
        crate::sends::deliver_job(&h.store, &key, &|_, _, _| Ok(harness::Sent::Sent)).unwrap();
        h.post_on(ROLE, "surveyor", t1);
        h.jobs.hold(false);
        h.tick();
        assert_eq!(h.row(first).end_reason, Some(EndReason::Waiting));
        h.clock.advance(Duration::from_secs(60));
        h.store.new_post(&reply("NEW-AFTER")).unwrap();
        // The same park goes on: its topic is the one the session was in.
        h.park(t1);
        h.jobs.hold(true);
        h.tick();
        let [(_, prompt)] = h.jobs.resumed().try_into().unwrap();
        assert!(prompt.contains("NEW-AFTER"), "{prompt}");
        assert!(!prompt.contains("DELIVERED-MID-RUN"), "{prompt}");
    }

    /// With a post delivered in its subject and nothing new in it, the
    /// resume prompt of a park or a post subject leaves the subject part out
    /// and does not put the delivered post back through it.
    #[test]
    fn a_delivered_post_is_not_restored_by_the_subject_part_of_a_park_resume() {
        let h = harness("");
        h.jobs.resumable();
        let t1 = ticket(&h.store, "one", &[]).id;
        h.jobs.hold(true);
        h.park(t1);
        let [first] = h.tick().try_into().unwrap();
        let topic = h.store.old_park_root(t1).unwrap();
        h.clock.advance(Duration::from_secs(60));
        h.store
            .new_post(&NewPost {
                sender: "owner".to_string(),
                addressee: None,
                kind: PostKind::Post,
                ticket: None,
                reply_to: Some(topic),
                body: "DELIVERED-MID-RUN".to_string(),
            })
            .unwrap();
        let key = h.row(first).job_key();
        crate::sends::deliver_job(&h.store, &key, &|_, _, _| Ok(harness::Sent::Sent)).unwrap();
        // Another post, elsewhere, so not every new post was delivered.
        h.post_on(ROLE, "surveyor", t1);
        h.jobs.hold(false);
        h.tick();
        h.clock.advance(Duration::from_secs(60));
        h.park(t1);
        h.jobs.hold(true);
        h.tick();
        let [(_, prompt)] = h.jobs.resumed().try_into().unwrap();
        assert!(!prompt.contains("DELIVERED-MID-RUN"), "{prompt}");
    }

    #[test]
    fn a_resume_prompt_carries_the_matched_lessons_and_a_changed_fixed_part() {
        let h = harness("");
        h.jobs.resumable();
        let root = h.post("surveyor", ROLE, PostKind::Post, None);
        h.jobs.hold(true);
        let [first] = h.tick().try_into().unwrap();
        h.post(ROLE, "", PostKind::Post, Some(root));
        h.jobs.hold(false);
        h.tick();
        assert_eq!(h.row(first).end_reason, Some(EndReason::Waiting));
        std::fs::write(
            h.config.role(ROLE).charter.unwrap(),
            "# Flywheel\n\nLand tickets, newest rule first.\n",
        )
        .unwrap();
        let new = NewLesson {
            role: ROLE.to_string(),
            kind: LessonKind::Fact,
            scopes: vec!["kind:topic".to_string()],
            evidence: format!("P-{root}"),
            text: "quote every URL in zsh".to_string(),
            replaces: None,
        };
        let lesson = h.store.add_lesson(&new, 8000).unwrap().id;
        h.clock.advance(Duration::from_secs(3600));
        h.post("surveyor", "", PostKind::Post, Some(root));
        h.jobs.hold(true);
        let [next] = h.tick().try_into().unwrap();
        let [(_, prompt)] = h.jobs.resumed().try_into().unwrap();
        assert!(prompt.contains("quote every URL in zsh"), "{prompt}");
        assert!(prompt.contains("newest rule first"), "{prompt}");
        assert!(prompt.contains("replaces the earlier one"), "{prompt}");
        assert!(h.row(next).lessons_applied.contains(&lesson));
    }

    #[test]
    fn a_restore_records_the_fixed_part_it_delivered_so_a_return_to_the_old_one_is_sent() {
        let h = harness("");
        h.jobs.resumable();
        let root = h.post("surveyor", ROLE, PostKind::Post, None);
        h.jobs.hold(true);
        let [first] = h.tick().try_into().unwrap();
        // The charter changes from A to B while the session runs, and a
        // compaction puts B back.
        let charter = h.config.role(ROLE).charter.unwrap();
        let a = std::fs::read_to_string(&charter).unwrap();
        std::fs::write(&charter, "# Flywheel\n\nLand tickets, newest rule first.\n").unwrap();
        let restored = h.restore(first, "m1");
        assert!(restored.contains("newest rule first"), "{restored}");
        // It changes back to A before the session's next activation: the
        // session holds B, so A is sent again.
        std::fs::write(&charter, &a).unwrap();
        h.post(ROLE, "", PostKind::Post, Some(root));
        h.jobs.hold(false);
        h.tick();
        assert_eq!(h.row(first).end_reason, Some(EndReason::Waiting));
        h.clock.advance(Duration::from_secs(3600));
        h.post("surveyor", "", PostKind::Post, Some(root));
        h.jobs.hold(true);
        h.tick();
        let [(_, prompt)] = h.jobs.resumed().try_into().unwrap();
        assert!(prompt.contains("replaces the earlier one"), "{prompt}");
        assert!(!prompt.contains("newest rule first"), "{prompt}");
    }

    #[test]
    fn a_compaction_whose_transcript_has_no_boundary_yet_is_counted_once() {
        let h = harness("");
        h.post("surveyor", ROLE, PostKind::Post, None);
        h.jobs.hold(true);
        let [id] = h.tick().try_into().unwrap();
        let path = h._dir.join("transcript.jsonl");
        std::fs::write(&path, "{\"type\":\"user\"}\n").unwrap();
        let hook = json!({"transcript_path": path});
        let (_, shown_seq, hash) = restore(&h.store, &h.config, id).unwrap();
        // The hook runs twice for the one compaction.
        for _ in 0..2 {
            restored(&h.store, id, &hook, shown_seq, Some(&hash)).unwrap();
        }
        assert_eq!(h.store.compactions_recorded(id).unwrap(), 1);
        // The session went on and compacted again: the transcript is longer.
        std::fs::write(&path, "{\"type\":\"user\"}\n{\"type\":\"assistant\"}\n").unwrap();
        restored(&h.store, id, &hook, shown_seq, Some(&hash)).unwrap();
        assert_eq!(h.store.compactions_recorded(id).unwrap(), 2);
    }

    #[test]
    fn a_compaction_whose_boundary_is_not_written_yet_is_not_read_as_the_earlier_one() {
        let h = harness("");
        h.post("surveyor", ROLE, PostKind::Post, None);
        h.jobs.hold(true);
        let [id] = h.tick().try_into().unwrap();
        let path = h._dir.join("transcript.jsonl");
        let boundary = |uuid: &str| {
            format!(
                "{{\"type\":\"system\",\"subtype\":\"compact_boundary\",\"uuid\":\"{uuid}\",\
                 \"compactMetadata\":{{\"preTokens\":9,\"postTokens\":3}}}}\n"
            )
        };
        let hook = json!({"transcript_path": path});
        let restore_now = || {
            let (_, shown_seq, hash) = restore(&h.store, &h.config, id).unwrap();
            restored(&h.store, id, &hook, shown_seq, Some(&hash)).unwrap()
        };
        // The first compaction's boundary is the last line: its id is the mark.
        let first = format!("{{\"type\":\"assistant\"}}\n{}", boundary("b1"));
        std::fs::write(&path, &first).unwrap();
        assert_eq!(
            compaction_of(&hook),
            (Some(9), Some(3), Some("turns:1".into()))
        );
        assert!(restore_now());
        // The session went on, and compacted again: a turn follows the old
        // boundary and the new one is not written yet.
        std::fs::write(&path, format!("{first}{{\"type\":\"assistant\"}}\n")).unwrap();
        let (before, after, mark) = compaction_of(&hook);
        assert_eq!((before, after), (None, None));
        assert_eq!(mark.as_deref(), Some("turns:2"));
        assert!(restore_now());
        assert_eq!(h.store.compactions_recorded(id).unwrap(), 2);
    }

    #[test]
    fn restores_straddling_one_boundarys_append_count_once_and_a_later_compaction_is_still_seen() {
        let h = harness("");
        h.post("surveyor", ROLE, PostKind::Post, None);
        h.jobs.hold(true);
        let [id] = h.tick().try_into().unwrap();
        let path = h._dir.join("transcript.jsonl");
        let boundary = "{\"type\":\"system\",\"subtype\":\"compact_boundary\",\"uuid\":\"b1\",\
                        \"compactMetadata\":{\"preTokens\":9,\"postTokens\":3}}\n";
        let hook = json!({"transcript_path": path});
        let restore_now = || {
            let (_, shown_seq, hash) = restore(&h.store, &h.config, id).unwrap();
            restored(&h.store, id, &hook, shown_seq, Some(&hash)).unwrap()
        };
        // One compaction: a restore before its boundary is written, another
        // after it is, and no turn of the model between them.
        std::fs::write(&path, "{\"type\":\"assistant\"}\n").unwrap();
        assert!(restore_now());
        std::fs::write(&path, format!("{{\"type\":\"assistant\"}}\n{boundary}")).unwrap();
        assert!(!restore_now());
        assert_eq!(h.store.compactions_recorded(id).unwrap(), 1);
        // A second compaction that no restore follows: seen is 2, recorded 1.
        assert!(unrestored(&h.store, id, Some(2)).unwrap());
    }

    /// Drive a park activation on a fresh ticket to `end`, then start the
    /// role's next activation on that ticket: both ids. The runner can
    /// resume any job, so only the end decides.
    fn next_after(end: EndReason) -> (Harness, i64, i64) {
        let h = harness("activation_max_minutes = 10");
        h.jobs.resumable();
        let t1 = ticket(&h.store, "one", &[]).id;
        let script = |state| {
            h.jobs
                .script_text(JobKind::Activation, state, JobOutput::None, "earlier words")
        };
        let again = |h: &Harness| {
            h.store.append_event(t1, "unparked", &json!({})).unwrap();
            h.park(t1);
            h.jobs.hold(true);
            let [next] = h.tick().try_into().unwrap();
            next
        };
        let first;
        let next;
        match end {
            EndReason::Settled => {
                h.jobs.hold(true);
                h.park(t1);
                [first] = h.tick().try_into().unwrap();
                h.store.append_event(t1, "unparked", &json!({})).unwrap();
                h.jobs.hold(false);
                h.tick();
                h.park(t1);
                h.jobs.hold(true);
                [next] = h.tick().try_into().unwrap();
            }
            EndReason::Waiting => {
                h.jobs.hold(true);
                h.park(t1);
                [first] = h.tick().try_into().unwrap();
                h.post_on(ROLE, "surveyor", t1);
                h.jobs.hold(false);
                h.tick();
                next = again(&h);
            }
            EndReason::Unsettled | EndReason::Failed => {
                script(match end {
                    EndReason::Failed => JobState::Failed,
                    _ => JobState::Succeeded,
                });
                h.park(t1);
                [first] = h.tick().try_into().unwrap();
                [next] = h.tick().try_into().unwrap();
            }
            EndReason::Timeout => {
                h.jobs.hold(true);
                h.park(t1);
                [first] = h.tick().try_into().unwrap();
                h.clock.advance(Duration::from_secs(10 * 60));
                [next] = h.tick().try_into().unwrap();
            }
            EndReason::Compacted => {
                script(JobState::Succeeded);
                h.park(t1);
                [first] = h.tick().try_into().unwrap();
                h.jobs.use_usage(Usage {
                    compactions: Some(1),
                    ..Usage::default()
                });
                [next] = h.tick().try_into().unwrap();
                h.jobs.use_usage(Usage::default());
            }
            EndReason::Stopped => {
                script(JobState::Succeeded);
                h.park(t1);
                [first] = h.tick().try_into().unwrap();
                h.store.stop_activation(first).unwrap();
                h.tick();
                next = again(&h);
            }
            EndReason::Interrupted => {
                h.jobs.script_cut(JobKind::Activation);
                h.jobs.hold(true);
                h.park(t1);
                [first] = h.tick().try_into().unwrap();
                restart_yardd(&h);
                h.jobs.hold(false);
                [next] = h.tick().try_into().unwrap();
            }
        }
        assert_eq!(h.row(first).end_reason, Some(end));
        (h, first, next)
    }

    #[test]
    fn the_next_activation_resumes_the_session_after_waiting_settled_unsettled_interrupted_timeout_or_failed()
     {
        for end in [
            EndReason::Waiting,
            EndReason::Settled,
            EndReason::Unsettled,
            EndReason::Interrupted,
            EndReason::Timeout,
            EndReason::Failed,
        ] {
            let (h, first, next) = next_after(end);
            let [(from, _)] = h.jobs.resumed().try_into().unwrap();
            assert_eq!(Some(from.0), h.row(first).handle, "{end:?}");
            let row = h.row(next);
            assert_eq!((row.resumes, row.resumed), (Some(first), true), "{end:?}");
        }
    }

    #[test]
    fn the_next_activation_starts_fresh_after_any_other_end() {
        for end in [EndReason::Stopped, EndReason::Compacted] {
            let (h, first, next) = next_after(end);
            assert!(h.jobs.resumed().is_empty(), "{end:?}");
            let row = h.row(next);
            assert_eq!((row.resumes, row.resumed), (Some(first), false), "{end:?}");
            let brief = h.jobs.started().last().unwrap().brief.clone();
            let text = format!("A-{first}'s final text:\nearlier words");
            assert!(brief.contains(&text), "{end:?}\n{brief}");
        }
    }

    /// The one restart of a `timeout` or `failed` end resumes the same
    /// session with one line saying why it stopped and what settles the
    /// subject; a `compacted` end's restart starts fresh (roles.md section
    /// 3, How an activation ends).
    #[test]
    fn a_timeout_or_failed_end_restarts_by_resuming_its_session_with_one_line() {
        for (end, why) in [
            (EndReason::Timeout, "timeout after 10 minutes"),
            (EndReason::Failed, "the job failed"),
        ] {
            let (h, first, next) = next_after(end);
            let row = h.row(next);
            assert_eq!(row.retry_of, Some(first), "{end:?}");
            assert_eq!((row.resumes, row.resumed), (Some(first), true), "{end:?}");
            let [(from, prompt)] = h.jobs.resumed().try_into().unwrap();
            assert_eq!(Some(from.0), h.row(first).handle, "{end:?}");
            let ticket = h.row(first).ticket.unwrap();
            assert_eq!(
                prompt,
                format!(
                    "Your last session stopped ({why}) before {ticket}'s park was unparked or \
                     answered; carry on."
                ),
                "{end:?}"
            );
        }
        let (h, first, next) = next_after(EndReason::Compacted);
        assert!(h.jobs.resumed().is_empty());
        let row = h.row(next);
        assert_eq!((row.resumes, row.resumed), (Some(first), false));
    }

    /// Something written while the stopped run's restart waited is shown to
    /// the resumed session after the line, not lost.
    #[test]
    fn a_stopped_runs_restart_shows_what_was_written_after_its_cursor() {
        let h = harness("");
        h.jobs.resumable();
        let t1 = ticket(&h.store, "one", &[]).id;
        h.jobs
            .script(JobKind::Activation, JobState::Failed, JobOutput::None);
        h.park(t1);
        let [_] = h.tick().try_into().unwrap();
        let new = NewPost {
            sender: "surveyor".to_string(),
            addressee: Some("owner".to_string()),
            kind: PostKind::Decision,
            ticket: Some(t1),
            reply_to: None,
            body: "marker-write-while-stopped".to_string(),
        };
        h.store.new_post(&new).unwrap();
        let [_] = h.tick().try_into().unwrap();
        let [(_, prompt)] = h.jobs.resumed().try_into().unwrap();
        assert!(
            prompt.starts_with("Your last session stopped (the job failed)"),
            "{prompt}"
        );
        assert!(prompt.contains("marker-write-while-stopped"), "{prompt}");
    }

    /// A ticket event newer than the session's cursor is shown after the
    /// line too, though nothing was written to the store.
    #[test]
    fn a_stopped_runs_restart_shows_a_ticket_event_newer_than_its_cursor() {
        let h = harness("");
        h.jobs.resumable();
        let t1 = ticket(&h.store, "one", &[]).id;
        h.jobs
            .script(JobKind::Activation, JobState::Failed, JobOutput::None);
        h.park(t1);
        let [_] = h.tick().try_into().unwrap();
        h.store
            .append_event(t1, "note", &json!({"text": "marker-event-while-stopped"}))
            .unwrap();
        let [_] = h.tick().try_into().unwrap();
        let [(_, prompt)] = h.jobs.resumed().try_into().unwrap();
        assert!(
            prompt.starts_with("Your last session stopped (the job failed)"),
            "{prompt}"
        );
        assert!(prompt.contains("marker-event-while-stopped"), "{prompt}");
    }

    /// A ticketless commitment firing is its own session, so its retry is found by
    /// `retry_of`: a timeout or failed end resumes the earlier job.
    #[test]
    fn a_timeout_or_failed_ticketless_firing_restarts_by_resuming_its_job() {
        for end in [EndReason::Timeout, EndReason::Failed] {
            let h = harness("activation_max_minutes = 10");
            h.jobs.resumable();
            match end {
                EndReason::Timeout => h.jobs.hold(true),
                _ => (0..2).for_each(|_| {
                    h.jobs
                        .script(JobKind::Activation, JobState::Failed, JobOutput::None)
                }),
            }
            let commitment = h
                .store
                .add_commitment(ROLE, "in:5m", "water the plants", 30)
                .unwrap();
            h.clock.advance(Duration::from_secs(6 * 60));
            h.store.fire_due().unwrap();
            let [first] = h.tick().try_into().unwrap();
            assert_eq!(h.row(first).ticket, None);
            assert_eq!(h.row(first).subject, format!("due:{}", commitment.id));
            if end == EndReason::Timeout {
                h.clock.advance(Duration::from_secs(10 * 60));
            }
            let [next] = h.tick().try_into().unwrap();
            assert_eq!(h.row(first).end_reason, Some(end), "{end:?}");
            let row = h.row(next);
            assert_eq!(
                (row.retry_of, row.resumes, row.resumed),
                (Some(first), Some(first), true),
                "{end:?}"
            );
            let [(from, prompt)] = h.jobs.resumed().try_into().unwrap();
            assert_eq!(Some(from.0), h.row(first).handle, "{end:?}");
            assert!(
                prompt.starts_with("Your last session stopped ("),
                "{prompt}"
            );
            assert!(
                prompt.ends_with("was done or dropped; carry on."),
                "{prompt}"
            );
        }
    }

    /// A restart resumed after a failed end that fails too is a failed
    /// resume: it gets one fresh restart, and that one failing alerts.
    #[test]
    fn a_resumed_restart_of_a_failed_end_that_fails_again_alerts() {
        let h = harness("");
        h.jobs.resumable();
        let t1 = ticket(&h.store, "one", &[]).id;
        h.jobs
            .script(JobKind::Activation, JobState::Failed, JobOutput::None);
        h.jobs
            .script(JobKind::Activation, JobState::Failed, JobOutput::None);
        h.jobs
            .script(JobKind::Activation, JobState::Failed, JobOutput::None);
        h.park(t1);
        let [first] = h.tick().try_into().unwrap();
        let [retry] = h.tick().try_into().unwrap();
        assert!(h.row(retry).resumed);
        let [fresh] = h.tick().try_into().unwrap();
        assert!(!h.row(fresh).resumed);
        assert!(h.alerts().is_empty());
        assert!(h.tick().is_empty());
        assert_eq!(h.row(first).end_reason, Some(EndReason::Failed));
        assert_eq!(h.row(retry).end_reason, Some(EndReason::Failed));
        assert_eq!(h.alerts().len(), 1);
    }

    #[test]
    fn a_new_park_resumes_the_last_session_on_its_ticket_with_the_park_as_the_prompt() {
        let (h, _, next) = next_after(EndReason::Settled);
        let [(_, prompt)] = h.jobs.resumed().try_into().unwrap();
        let park = h.row(next).subject;
        let seq = park.strip_prefix("park:").unwrap();
        assert!(prompt.contains(&format!("Park E-{seq}")), "{prompt}");
    }

    /// A resume on a second park of the same ticket sends only what the
    /// session was not shown (roles.md section 10, Boundaries): the events
    /// after the first activation's prompt and the new park's report, never
    /// the first park, the events before it or the ticket's lead again.
    #[test]
    fn a_resume_on_a_second_park_sends_only_the_events_since_and_the_new_park() {
        let h = harness("");
        h.jobs.resumable();
        let t1 = ticket(&h.store, "one", &[]).id;
        let old = h
            .store
            .append_event(t1, "note", &json!({"text": "OLD-EVENT"}))
            .unwrap()
            .seq;
        h.jobs.hold(true);
        let first_park = h.park_saying(t1, "FIRST-REPORT");
        let [first] = h.tick().try_into().unwrap();
        // Written while the first activation runs: after its prompt.
        let new = h
            .store
            .append_event(t1, "note", &json!({"text": "NEW-EVENT"}))
            .unwrap()
            .seq;
        h.store.append_event(t1, "unparked", &json!({})).unwrap();
        h.jobs.hold(false);
        h.tick();
        assert_eq!(h.row(first).end_reason, Some(EndReason::Settled));
        let session = h
            .store
            .role_session(h.row(first).session_id.unwrap())
            .unwrap();
        let shown = session.shown_event.unwrap();
        assert!(old < shown && first_park <= shown && new > shown, "{shown}");
        let second_park = h.park_saying(t1, "SECOND-REPORT");
        h.jobs.hold(true);
        let [_] = h.tick().try_into().unwrap();
        let prompt = h.jobs.resumed().last().unwrap().1.clone();
        let subject = section(&prompt, "Subject");
        assert!(subject.contains("SECOND-REPORT"), "{prompt}");
        assert!(!prompt.contains("FIRST-REPORT"), "{prompt}");
        assert!(
            subject.contains(&format!("Park E-{second_park}")),
            "{prompt}"
        );
        assert!(subject.contains(&format!("- E-{new} ")), "{prompt}");
        assert!(subject.contains("NEW-EVENT"), "{prompt}");
        assert!(subject.contains(" unparked: "), "{prompt}");
        assert!(!prompt.contains("OLD-EVENT"), "{prompt}");
        assert!(!prompt.contains(&format!("E-{first_park}")), "{prompt}");
        assert!(!prompt.contains(&format!("E-{old} ")), "{prompt}");
        // The ticket's lead and done-when list were sent with the first.
        assert!(!prompt.contains("Done when:"), "{prompt}");
        // Every event since is listed, and nothing else in the part.
        let listed = subject
            .lines()
            .filter(|line| line.starts_with("- E-"))
            .count();
        assert_eq!(listed, 2, "{prompt}");
    }

    /// A park's report is sent to a session that was never on that park,
    /// even when the event cursor is past it: the first prompt listed the
    /// park as one event line.
    #[test]
    fn a_second_park_that_existed_at_the_first_prompt_still_gets_its_report() {
        let h = harness("");
        h.jobs.resumable();
        let t1 = ticket(&h.store, "one", &[]).id;
        h.jobs.hold(true);
        h.park_saying(t1, "FIRST-REPORT");
        let second = h.park_saying(t1, "SECOND-REPORT");
        let [first] = h.tick().try_into().unwrap();
        h.store.append_event(t1, "unparked", &json!({})).unwrap();
        h.jobs.hold(false);
        h.tick();
        assert_eq!(h.row(first).end_reason, Some(EndReason::Settled));
        // The second park's activation follows the first and resumes it.
        let prompt = h.jobs.resumed().last().unwrap().1.clone();
        let subject = section(&prompt, "Subject");
        assert!(subject.contains(&format!("Park E-{second}")), "{prompt}");
        assert!(subject.contains("SECOND-REPORT"), "{prompt}");
    }

    /// A post activation shows no ticket events, so a later park resume
    /// has not been shown them: it gets the whole subject part.
    #[test]
    fn a_park_resume_after_a_post_activation_still_sends_the_old_events() {
        let h = harness("");
        h.jobs.resumable();
        let t1 = ticket(&h.store, "one", &[]).id;
        h.store
            .append_event(t1, "note", &json!({"text": "OLD-EVENT"}))
            .unwrap();
        let root = h.post_on("surveyor", ROLE, t1);
        h.jobs.hold(true);
        let [post] = h.tick().try_into().unwrap();
        h.post(ROLE, "", PostKind::Post, Some(root));
        h.jobs.hold(false);
        h.tick();
        assert_eq!(h.row(post).end_reason, Some(EndReason::Waiting));
        let prompt = h.resumed_park(t1);
        assert!(
            section(&prompt, "Subject").contains("OLD-EVENT"),
            "{prompt}"
        );
        // That prompt listed the events: the next park resume sends none of them.
        h.store.append_event(t1, "unparked", &json!({})).unwrap();
        h.jobs.hold(false);
        h.tick();
        let again = h.resumed_park(t1);
        assert!(!again.contains("OLD-EVENT"), "{again}");
    }

    /// A post subject resumed in the ticket's session is its post, not the
    /// earlier activations' final text the session holds already.
    #[test]
    fn a_post_resumed_in_a_ticket_session_leaves_out_the_earlier_final_text() {
        let h = harness("");
        h.jobs.resumable();
        let t1 = ticket(&h.store, "one", &[]).id;
        let first = h.post_on("surveyor", ROLE, t1);
        h.post_on("surveyor", ROLE, t1);
        h.jobs.hold(true);
        let [a] = h.tick().try_into().unwrap();
        h.post(ROLE, "", PostKind::Post, Some(first));
        h.jobs.hold(false);
        h.tick();
        assert_eq!(h.row(a).end_reason, Some(EndReason::Waiting));
        let prompt = h.jobs.resumed().last().unwrap().1.clone();
        let subject = section(&prompt, "Subject");
        assert!(subject.contains("about the ticket"), "{prompt}");
        assert!(!subject.contains("final text"), "{prompt}");
        assert!(!subject.contains("Earlier activations"), "{prompt}");
    }

    #[test]
    fn a_park_activation_that_opened_a_topic_is_resumed_by_the_reply() {
        let h = harness("");
        h.jobs.resumable();
        h.jobs.hold(true);
        let t1 = ticket(&h.store, "one", &[]).id;
        h.park(t1);
        let [first] = h.tick().try_into().unwrap();
        let root = h.post_on(ROLE, "surveyor", t1);
        h.jobs.hold(false);
        h.tick();
        assert_eq!(h.row(first).end_reason, Some(EndReason::Waiting));
        let reply = h.post("surveyor", "", PostKind::Post, Some(root));
        h.jobs.hold(true);
        let [next] = h.tick().try_into().unwrap();
        assert_eq!(h.row(next).subject, format!("topic:{root}"));
        let [(_, prompt)] = h.jobs.resumed().try_into().unwrap();
        assert!(prompt.contains(&format!("P-{reply}")), "{prompt}");
        assert_eq!(h.row(next).resumes, Some(first));
    }

    /// A park activation on `t1` that opened a topic to `surveyor` and
    /// ended `waiting` with `text` as its final text: the topic's root.
    fn waiting_on_surveyor(h: &Harness, t1: TicketId, text: &str) -> (i64, i64) {
        h.jobs.hold(true);
        h.jobs.script_text(
            JobKind::Activation,
            JobState::Succeeded,
            JobOutput::None,
            text,
        );
        h.park(t1);
        let [first] = h.tick().try_into().unwrap();
        let root = h.post_on(ROLE, "surveyor", t1);
        h.jobs.hold(false);
        h.tick();
        assert_eq!(h.row(first).end_reason, Some(EndReason::Waiting));
        (first, root)
    }

    #[test]
    fn a_park_hand_off_whose_session_cannot_be_resumed_starts_fresh_with_the_park_activations_text()
    {
        let h = harness("");
        let t1 = ticket(&h.store, "one", &[]).id;
        let (first, root) = waiting_on_surveyor(&h, t1, "asked surveyor about scope");
        h.post("surveyor", "", PostKind::Post, Some(root));
        h.jobs.hold(true);
        let [next] = h.tick().try_into().unwrap();
        assert!(h.jobs.resumed().is_empty());
        assert_eq!(h.row(next).subject, format!("topic:{root}"));
        let brief = h.jobs.started().last().unwrap().brief.clone();
        let text = format!("A-{first}'s final text:\nasked surveyor about scope");
        assert!(brief.contains(&text), "{brief}");
    }

    #[test]
    fn a_resume_that_fails_after_it_launched_restarts_fresh_with_the_session_it_tried_to_resume() {
        let h = harness("");
        h.jobs.resumable();
        let t1 = ticket(&h.store, "one", &[]).id;
        let (first, root) = waiting_on_surveyor(&h, t1, "asked surveyor about scope");
        h.post("surveyor", "", PostKind::Post, Some(root));
        h.jobs.hold(false);
        h.jobs.script_text(
            JobKind::Activation,
            JobState::Failed,
            JobOutput::None,
            "no such session",
        );
        let [resumed] = h.tick().try_into().unwrap();
        assert_eq!(h.row(resumed).resumes, Some(first));
        assert_eq!(h.jobs.resumed().len(), 1);
        let [restart] = h.tick().try_into().unwrap();
        assert_eq!(h.row(resumed).end_reason, Some(EndReason::Failed));
        assert_eq!(h.row(restart).retry_of, Some(resumed));
        assert!(!h.row(restart).resumed);
        assert_eq!(h.jobs.resumed().len(), 1);
        let brief = h.jobs.started().last().unwrap().brief.clone();
        let text = format!("A-{first}'s final text, which A-{resumed} tried to resume:\nasked");
        assert!(brief.contains(&text), "{brief}");
    }

    #[test]
    fn a_failed_resume_does_not_use_up_the_fresh_starts_retry() {
        let h = harness("");
        h.jobs.resumable();
        let t1 = ticket(&h.store, "one", &[]).id;
        let (first, root) = waiting_on_surveyor(&h, t1, "asked surveyor about scope");
        h.post("surveyor", "", PostKind::Post, Some(root));
        h.jobs.hold(false);
        for _ in 0..3 {
            h.jobs
                .script(JobKind::Activation, JobState::Failed, JobOutput::None);
        }
        let [resumed] = h.tick().try_into().unwrap();
        let [fresh] = h.tick().try_into().unwrap();
        assert_eq!(h.row(resumed).resumes, Some(first));
        assert_eq!(h.row(fresh).retry_of, Some(resumed));
        // The fresh start fails too: it is restarted once, as any first
        // failure is, and the owner hears of nothing yet.
        let [again] = h.tick().try_into().unwrap();
        assert_eq!(h.row(again).retry_of, Some(fresh));
        assert!(h.alerts().is_empty());
        assert!(h.tick().is_empty());
        let [alert] = h.alerts().try_into().unwrap();
        assert!(alert.contains(&format!("A-{again}")) && alert.contains("twice"));
    }

    #[test]
    fn a_resume_prompt_over_its_budget_keeps_the_first_and_the_newest_post_and_counts_the_rest() {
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
        let big = |n: usize| NewPost {
            sender: "surveyor".to_string(),
            addressee: None,
            kind: PostKind::Post,
            ticket: None,
            reply_to: Some(root),
            body: format!("reply {n}\n{}", "x".repeat(6_000)),
        };
        let ids: Vec<i64> = (0..9)
            .map(|n| {
                let post = h.store.new_post_with(&big(n), &[], (None, None), None);
                post.unwrap().id
            })
            .collect();
        h.jobs.hold(true);
        h.tick();
        let [(_, prompt)] = h.jobs.resumed().try_into().unwrap();
        // The heads and notices only: the bodies are long.
        let digest: Vec<&str> = prompt
            .lines()
            .filter(|line| line.starts_with("### P-") || line.contains("left out"))
            .collect();
        let shown = crate::brief::shown_posts(&prompt);
        // The root was in the first brief: what is new starts after it.
        assert!(!shown.contains(&root), "{digest:?}");
        // Addressed to the role: each whole, none cut or left out, whatever
        // the subject budget (section 10; F-1510).
        assert_eq!(shown, ids, "{digest:?}");
        let line = format!("new posts left out; `yard read --topic {root}`");
        assert!(!prompt.contains(&line), "{digest:?}");
    }

    #[test]
    fn an_activation_key_is_one_a_worker_takes_and_names_its_kind() {
        let h = harness("");
        h.post("surveyor", ROLE, PostKind::Post, None);
        let [row] = h.rows().try_into().unwrap();
        let key = row.job_key();
        assert_eq!(crate::worker::key_ticket(&key), Some("t-0"));
        assert_eq!(crate::worker::key_kind(&key), Some(JobKind::Activation));
        h.tick();
        assert_eq!(h.jobs.started()[0].ticket, TicketId(0));
    }

    #[test]
    fn an_activation_gets_a_role_token_that_works_only_while_it_runs() {
        let h = harness("");
        h.jobs.hold(true);
        h.post("surveyor", ROLE, PostKind::Post, None);
        let [id] = h.tick().try_into().unwrap();
        let token = h.jobs.started()[0].activation.clone().unwrap().token;
        let hash = crate::service::actor::hash(&token);
        let row = h.store.token_by_hash(&hash).unwrap().unwrap();
        assert_eq!(row.identity, format!("role:{ROLE}"));
        assert_eq!(row.activation_id, Some(id));
        assert!(h.store.token_used(row.id, "test").unwrap());
        h.store.stop_activation(id).unwrap();
        h.tick();
        assert_eq!(h.row(id).end_reason, Some(EndReason::Stopped));
        assert!(!h.store.token_used(row.id, "test").unwrap());
        let row = h.store.token_by_hash(&hash).unwrap().unwrap();
        assert!(row.revoked_at.is_some());
    }

    #[test]
    fn the_cap_counts_what_a_running_job_reported_and_across_midnight() {
        let h =
            harness("max_tokens_per_day = 100\nmax_parallel = 4\nactivation_max_minutes = 3000");
        h.jobs.hold(true);
        h.jobs.use_tokens(Some(100));
        h.post("surveyor", ROLE, PostKind::Post, None);
        let [first] = h.tick().try_into().unwrap();
        assert!(h.tick().is_empty());
        assert_eq!(h.row(first).state, ActivationState::Running);
        assert_eq!(h.row(first).tokens, Some(100));
        assert_eq!(h.store.activation_tokens_today(ROLE).unwrap(), 100);
        // Another subject waits though the role has a free place.
        h.post("switchyard", ROLE, PostKind::Post, None);
        assert!(h.tick().is_empty());
        assert_eq!(h.alerts().len(), 1);
        // The day turns while the first still runs: its figure still counts.
        h.clock.advance(DAY);
        assert!(h.tick().is_empty());
        assert_eq!(h.store.activation_tokens_today(ROLE).unwrap(), 100);
        assert_eq!(h.alerts().len(), 2, "one alert for the new day");
    }

    #[test]
    fn a_manual_start_is_held_by_the_cap_unless_it_is_an_owners_note() {
        let h = harness("max_tokens_per_day = 100");
        h.jobs.use_tokens(Some(100));
        let root = h.post("surveyor", ROLE, PostKind::Post, None);
        let [first] = h.tick().try_into().unwrap();
        h.store.stop_activation(first).unwrap();
        h.tick();
        let topic = Subject::of(SubjectKind::Topic, Some(root));
        let manual = h.store.start_activation(ROLE, topic, ROLE).unwrap();
        assert!(!manual.uncapped);
        assert!(h.tick().is_empty());
        assert_eq!(h.row(manual.id).state, ActivationState::Queued);
        let note = h.post("owner", ROLE, PostKind::Post, None);
        let [started] = h.tick().try_into().unwrap();
        h.store.stop_activation(started).unwrap();
        h.tick();
        let again = Subject::of(SubjectKind::Post, Some(note));
        let manual = h.store.start_activation(ROLE, again, ROLE).unwrap();
        assert!(manual.uncapped);
        assert_eq!(h.tick(), vec![manual.id]);
    }

    #[test]
    fn an_owner_answer_to_a_roles_question_starts_the_role_with_the_answer_as_subject() {
        let h = harness("");
        let question = h.post(ROLE, "owner", PostKind::Question, None);
        let answer = h
            .store
            .new_post(&NewPost {
                sender: "owner".to_string(),
                addressee: Some(ROLE.to_string()),
                kind: PostKind::Answer,
                ticket: None,
                reply_to: Some(question),
                body: "yes".to_string(),
            })
            .unwrap()
            .id;
        h.tick();
        let subjects: Vec<_> = h.rows().iter().map(|r| r.subject.clone()).collect();
        assert!(subjects.contains(&format!("post:{answer}")), "{subjects:?}");
    }

    /// `sender`'s `kind` post to `to`, a reply to `reply_to`.
    fn reply_to_role(h: &Harness, sender: &str, to: &str, kind: PostKind, reply_to: i64) -> i64 {
        h.store
            .new_post(&NewPost {
                sender: sender.to_string(),
                addressee: Some(to.to_string()),
                kind,
                ticket: None,
                reply_to: Some(reply_to),
                body: "text".to_string(),
            })
            .unwrap()
            .id
    }

    #[test]
    fn an_owner_decision_in_a_thread_starts_the_role_with_the_decision_as_subject() {
        let h = harness("");
        let root = h.post("surveyor", ROLE, PostKind::Post, None);
        h.tick();
        let reply = h.post("surveyor", ROLE, PostKind::Post, Some(root));
        h.tick();
        let decision = reply_to_role(&h, "owner", ROLE, PostKind::Decision, reply);
        let subjects: Vec<_> = h.rows().iter().map(|r| r.subject.clone()).collect();
        assert!(
            subjects.contains(&format!("post:{decision}")),
            "{subjects:?}"
        );
    }

    #[test]
    fn an_owner_answer_in_an_attached_topic_starts_nothing() {
        let h = harness("attach_stale_secs = 60");
        let question = h.post(ROLE, "owner", PostKind::Question, None);
        h.store.attach_topic(question, ROLE).unwrap();
        let before = h.rows().len();
        reply_to_role(&h, "owner", ROLE, PostKind::Answer, question);
        assert_eq!(h.rows().len(), before);
    }

    #[test]
    fn a_reply_to_a_role_in_a_settled_thread_starts_it_when_idle() {
        let h = harness("");
        let question = h.post(ROLE, "owner", PostKind::Question, None);
        reply_to_role(&h, "owner", ROLE, PostKind::Answer, question);
        for row in h.rows() {
            h.store.stop_activation(row.id).unwrap();
        }
        h.tick();
        let reply = h.post("surveyor", ROLE, PostKind::Post, Some(question));
        let queued = h
            .rows()
            .into_iter()
            .filter(|r| r.state == ActivationState::Queued);
        let subjects: Vec<_> = queued.map(|r| r.subject).collect();
        assert_eq!(subjects, vec![format!("topic:{question}")], "reply {reply}");
    }

    #[test]
    fn a_reply_to_a_role_in_a_settled_thread_queues_it_while_the_role_is_busy() {
        let h = harness("");
        h.jobs.hold(true);
        let question = h.post(ROLE, "owner", PostKind::Question, None);
        reply_to_role(&h, "owner", ROLE, PostKind::Answer, question);
        h.tick();
        h.post("surveyor", ROLE, PostKind::Post, Some(question));
        let subjects: Vec<_> = h.rows().into_iter().map(|r| r.subject).collect();
        assert!(
            subjects.contains(&format!("topic:{question}")),
            "{subjects:?}"
        );
    }

    #[test]
    fn a_job_that_finished_before_yardd_saw_the_limit_is_not_a_timeout() {
        let h = harness("activation_max_minutes = 10");
        h.jobs.hold(true);
        let root = h.post("surveyor", ROLE, PostKind::Post, None);
        let [id] = h.tick().try_into().unwrap();
        h.post(ROLE, "", PostKind::Post, Some(root));
        h.store.resolve_topic(root, "yardd", Some("done")).unwrap();
        h.jobs.hold(false);
        h.clock.advance(Duration::from_secs(20 * 60));
        assert!(h.tick().is_empty());
        assert_eq!(h.row(id).end_reason, Some(EndReason::Settled));
        assert!(h.jobs.stopped().is_empty());
        assert_eq!(h.rows().len(), 1, "no retry");
    }

    #[test]
    fn a_result_that_cannot_be_read_leaves_it_running_until_it_can() {
        let h = harness("");
        h.post("surveyor", ROLE, PostKind::Post, None);
        let [id] = h.tick().try_into().unwrap();
        h.jobs.fail_next_result();
        assert!(h.tick().is_empty());
        let row = h.row(id);
        assert_eq!((row.state, row.tokens), (ActivationState::Running, None));
        h.tick();
        let row = h.row(id);
        assert_eq!(row.state, ActivationState::Ended);
        assert_eq!((row.tokens, row.usage.as_deref()), (Some(100), None));
        assert!(row.log.is_some());
    }

    #[test]
    fn a_stop_whose_result_cannot_be_read_is_ended_when_it_can() {
        let h = harness("");
        h.jobs.hold(true);
        h.jobs.use_tokens(Some(40));
        h.post("surveyor", ROLE, PostKind::Post, None);
        let [id] = h.tick().try_into().unwrap();
        h.store.stop_activation(id).unwrap();
        h.jobs.fail_next_result();
        h.tick();
        assert_eq!(h.row(id).state, ActivationState::Running);
        h.tick();
        let row = h.row(id);
        assert_eq!(
            (row.end_reason, row.tokens),
            (Some(EndReason::Stopped), Some(40))
        );
        assert_eq!(row.usage, None);
    }

    #[test]
    fn a_role_with_no_budget_waits_for_the_owner() {
        let h = build("");
        h.post("surveyor", ROLE, PostKind::Post, None);
        h.post("surveyor", ROLE, PostKind::Alert, None);
        assert!(h.rows().is_empty());
        let note = h.post("owner", ROLE, PostKind::Post, None);
        let [row] = h.rows().try_into().unwrap();
        assert_eq!(row.subject, format!("post:{note}"));
    }

    #[test]
    fn an_owners_reply_in_a_park_topic_with_a_session_attached_starts_nothing() {
        let h = harness("attach_stale_secs = 60");
        let t1 = ticket(&h.store, "one", &[]).id;
        h.park(t1);
        let [id] = h.tick().try_into().unwrap();
        h.store.stop_activation(id).unwrap();
        h.tick();
        let topic = h.store.old_park_root(t1).unwrap();
        h.store.attach_topic(topic, ROLE).unwrap();
        h.post("owner", "", PostKind::Post, Some(topic));
        assert_eq!(h.rows().len(), 1, "{:?}", h.rows());
        h.clock.advance(Duration::from_secs(61));
        h.post("owner", "", PostKind::Post, Some(topic));
        assert_eq!(h.rows().len(), 2);
    }

    #[test]
    fn a_spend_stop_starts_a_park_activation_its_taker_settles_by_unparking() {
        let h = harness("");
        let t1 = ticket(&h.store, "one", &[]).id;
        let stop = h
            .store
            .append_event(t1, "spend.stopped", &json!({"median_tokens": 100}))
            .unwrap()
            .seq;
        let [row] = h.rows().try_into().unwrap();
        assert_eq!(row.subject, format!("park:{stop}"));
        let [id] = h.tick().try_into().unwrap();
        assert!(
            h.jobs.started()[0]
                .brief
                .contains(&format!("Park E-{stop}"))
        );
        // A reply in its park topic is an event on the same subject.
        let topic = h.store.old_park_root(t1).unwrap();
        h.post("owner", "", PostKind::Post, Some(topic));
        assert_eq!(h.rows().len(), 1);
        h.store.append_event(t1, "unparked", &json!({})).unwrap();
        h.tick();
        assert_eq!(h.row(id).end_reason, Some(EndReason::Settled));
    }

    #[test]
    fn a_returning_park_carries_an_earlier_topic_activation_on_its_ticket() {
        let h = harness("");
        let t1 = ticket(&h.store, "one", &[]).id;
        let root = h.post_on("surveyor", ROLE, t1);
        let [earlier] = h.tick().try_into().unwrap();
        h.store.stop_activation(earlier).unwrap();
        h.tick();
        assert_eq!(h.row(earlier).subject, format!("topic:{root}"));
        h.park(t1);
        h.tick();
        let brief = &h.jobs.started()[1].brief;
        assert!(brief.contains(&format!("- A-{earlier} (topic:")), "{brief}");
    }

    /// Whether a post waits to be sent to running activation `row`
    /// (`docs/design/harness.md` section 2): it is read in that run, so it
    /// does not mark the row to run again unless it is never delivered.
    fn waits_to_be_sent(store: &Store, row: &Activation) -> bool {
        !row.again
            && store
                .sends_for(&row.job_key())
                .unwrap()
                .iter()
                .any(|send| send.state == "pending")
    }

    #[test]
    fn an_event_that_came_while_it_ran_starts_another_though_it_settled() {
        let h = harness("");
        h.jobs.hold(true);
        let root = h.post("surveyor", ROLE, PostKind::Post, None);
        let [id] = h.tick().try_into().unwrap();
        h.post("surveyor", "", PostKind::Post, Some(root));
        assert!(waits_to_be_sent(&h.store, &h.row(id)));
        h.post(ROLE, "", PostKind::Post, Some(root));
        h.store.resolve_topic(root, "yardd", Some("done")).unwrap();
        h.jobs.hold(false);
        h.tick();
        assert_eq!(h.row(id).end_reason, Some(EndReason::Settled));
        let [_, next] = h.rows().try_into().unwrap();
        assert_eq!(
            (next.subject, next.retry_of),
            (format!("topic:{root}"), None)
        );
    }

    #[test]
    fn a_park_activation_waiting_on_a_topic_it_opened_ends_waiting() {
        let h = harness("");
        h.jobs.hold(true);
        let t1 = ticket(&h.store, "one", &[]).id;
        h.park(t1);
        let [id] = h.tick().try_into().unwrap();
        // It passes the question on, to a role that owes the next post.
        h.post_on(ROLE, "surveyor", t1);
        h.jobs.hold(false);
        h.tick();
        assert_eq!(h.row(id).end_reason, Some(EndReason::Waiting));
        assert!(h.alerts().is_empty());
        assert_eq!(h.rows().len(), 1, "waiting is not retried");
    }

    #[test]
    fn a_start_whose_reply_was_lost_is_found_by_its_key_and_not_started_twice() {
        let h = harness("");
        h.jobs.hold(true);
        h.jobs.fail_next_start(true);
        let root = h.post("surveyor", ROLE, PostKind::Post, None);
        assert!(h.tick().is_empty(), "the start reported an error");
        let [row] = h.rows().try_into().unwrap();
        assert_eq!(h.row(row.id).state, ActivationState::Running);
        assert_eq!(h.jobs.started().len(), 1, "the job launched");
        h.tick();
        assert_eq!(h.row(row.id).state, ActivationState::Running);
        assert_eq!((h.rows().len(), h.jobs.started().len()), (1, 1));
        assert!(h.jobs.stopped().is_empty());
        h.jobs.hold(false);
        h.post(ROLE, "", PostKind::Post, Some(root));
        h.store.resolve_topic(root, "yardd", Some("done")).unwrap();
        h.tick();
        assert_eq!(h.row(row.id).end_reason, Some(EndReason::Settled));
        assert_eq!((h.rows().len(), h.jobs.started().len()), (1, 1));
    }

    #[test]
    fn a_start_that_launched_nothing_stops_its_key_before_it_ends_failed_and_restarts() {
        let h = harness("");
        h.jobs.fail_next_start(false);
        h.post("surveyor", ROLE, PostKind::Post, None);
        assert!(h.tick().is_empty());
        let [row] = h.rows().try_into().unwrap();
        assert_eq!(h.row(row.id).state, ActivationState::Running);
        assert!(h.jobs.stopped().is_empty());
        let [retry] = h.tick().try_into().unwrap();
        assert_eq!(h.jobs.stopped(), vec![row.job_key()]);
        assert_eq!(h.row(row.id).end_reason, Some(EndReason::Failed));
        assert_eq!(h.row(retry).retry_of, Some(row.id));
    }

    #[test]
    fn a_job_the_supervisor_cancelled_while_yardd_was_down_ends_as_a_timeout() {
        let h = harness("activation_max_minutes = 10");
        let note = "worked\nyard: the job ran past its timeout of 660 s and was cancelled\n";
        h.jobs
            .script_text(JobKind::Activation, JobState::Failed, JobOutput::None, note);
        h.post("surveyor", ROLE, PostKind::Post, None);
        let [id] = h.tick().try_into().unwrap();
        h.clock.advance(Duration::from_secs(11 * 60));
        let [restart] = h.tick().try_into().unwrap();
        assert_eq!(h.row(id).end_reason, Some(EndReason::Timeout));
        assert_eq!(h.row(restart).retry_of, Some(id));
    }

    #[test]
    fn an_event_after_a_stop_was_requested_starts_a_fresh_activation() {
        let h = harness("");
        h.jobs.hold(true);
        let root = h.post("surveyor", ROLE, PostKind::Post, None);
        let [id] = h.tick().try_into().unwrap();
        // Before the stop: dropped with the activation. After it: kept.
        h.post("surveyor", "", PostKind::Post, Some(root));
        h.store.stop_activation(id).unwrap();
        assert!(!h.row(id).again);
        h.post("surveyor", "", PostKind::Post, Some(root));
        let [fresh] = h.tick().try_into().unwrap();
        assert_eq!(h.row(id).end_reason, Some(EndReason::Stopped));
        let fresh = h.row(fresh);
        assert_eq!(
            (fresh.subject, fresh.retry_of),
            (format!("topic:{root}"), None)
        );
        assert!(h.alerts().is_empty());
        // One event before the stop alone starts nothing.
        h.store.stop_activation(fresh.id).unwrap();
        h.tick();
        assert_eq!(h.rows().len(), 2);
    }

    #[test]
    fn a_repeated_park_of_one_reason_finds_the_topic_the_first_opened() {
        let h = harness("");
        let t1 = ticket(&h.store, "one", &[]).id;
        h.park(t1);
        let topic = h.store.old_park_root(t1).unwrap();
        h.clock.advance(Duration::from_secs(60));
        let second = h.park(t1);
        assert_eq!(h.store.parks().unwrap().len(), 1, "the topic is kept");
        let event = h
            .store
            .events(t1)
            .unwrap()
            .into_iter()
            .find(|event| event.seq == second)
            .unwrap();
        assert_eq!(h.store.park_topic(&event).unwrap(), Some(topic));
        // A reason that differs opens a new topic, and the first's event
        // still finds the first.
        h.clock.advance(Duration::from_secs(60));
        let payload = json!({"step": "build", "reason": "ci_failed"});
        let third = h.store.append_event(t1, "parked", &payload).unwrap();
        let newest = h.store.old_park_root(t1).unwrap();
        assert_ne!(newest, topic);
        assert_eq!(h.store.park_topic(&third).unwrap(), Some(newest));
    }

    #[test]
    fn a_manual_start_on_an_attached_topic_is_refused_until_the_heartbeat_goes_stale() {
        let h = harness("attach_stale_secs = 60");
        let root = h.post("surveyor", ROLE, PostKind::Post, None);
        h.store.attach_topic(root, ROLE).unwrap();
        assert!(h.rows().is_empty());
        let subject = Subject::of(SubjectKind::Topic, Some(root));
        let error = h
            .store
            .start_activation(ROLE, subject, "owner")
            .unwrap_err();
        assert!(error.to_string().contains("attached"), "{error}");
        assert!(h.rows().is_empty() && h.tick().is_empty());
        h.clock.advance(Duration::from_secs(61));
        h.store.start_activation(ROLE, subject, "owner").unwrap();
        assert_eq!(h.tick().len(), 1);
    }

    #[test]
    fn a_reply_to_an_owners_ticketless_note_while_it_runs_starts_no_second_on_the_topic() {
        let h = harness("");
        h.jobs.hold(true);
        let note = h.post("owner", ROLE, PostKind::Post, None);
        let [id] = h.tick().try_into().unwrap();
        assert_eq!(h.row(id).subject, format!("post:{note}"));
        h.post("owner", "", PostKind::Post, Some(note));
        let [row] = h.rows().try_into().unwrap();
        // The reply is an event on the running subject, sent to it.
        assert!(waits_to_be_sent(&h.store, &row), "{row:?}");
        assert_eq!(h.tick().len(), 0);
        assert_eq!(h.rows().len(), 1);
    }

    #[test]
    fn attaching_drops_the_queued_activations_of_the_threads_posts_and_park() {
        let h = harness("");
        let note = h.post("owner", ROLE, PostKind::Post, None);
        assert_eq!(h.rows()[0].subject, format!("post:{note}"));
        h.store.attach_topic(note, ROLE).unwrap();
        assert!(h.rows().is_empty() && h.tick().is_empty());
        let t1 = ticket(&h.store, "one", &[]).id;
        h.park(t1);
        assert_eq!(h.rows().len(), 1);
        let topic = h.store.old_park_root(t1).unwrap();
        h.store.attach_topic(topic, ROLE).unwrap();
        assert!(h.rows().is_empty() && h.tick().is_empty());
    }

    #[test]
    fn an_activation_that_ends_after_an_attach_starts_no_restart_or_follow_up() {
        let h = harness("");
        h.jobs.hold(true);
        let root = h.post("surveyor", ROLE, PostKind::Post, None);
        let [id] = h.tick().try_into().unwrap();
        h.post("surveyor", "", PostKind::Post, Some(root));
        assert!(waits_to_be_sent(&h.store, &h.row(id)));
        h.store.attach_topic(root, ROLE).unwrap();
        h.jobs.hold(false);
        assert!(h.tick().is_empty());
        // Unsettled, with an event while it ran, and nothing starts.
        assert_eq!(h.row(id).end_reason, Some(EndReason::Unsettled));
        assert_eq!(h.rows().len(), 1);
        assert!(h.alerts().is_empty());
    }

    #[test]
    fn a_note_tagging_another_role_starts_it_too_and_the_addressee_only_once() {
        let other_dir = crate::testing::TempDir::new("activation-charter", "other");
        let other = other_dir.join("charter.md");
        let text = format!(
            "# Switchyard\n\nLand tickets.\n{}",
            crate::config::testing::MAY_DECIDE
        );
        std::fs::write(&other, text).unwrap();
        let h = build(&format!(
            "max_tokens_per_day = 100\n[roles.switchyard]\ncharter = {:?}\n\
             model = {{ model = \"model-b\", family = \"family-b\" }}\n",
            other.display().to_string()
        ));
        let new = NewPost {
            sender: "owner".to_string(),
            addressee: Some(ROLE.to_string()),
            kind: PostKind::Post,
            ticket: None,
            reply_to: None,
            body: "both of you".to_string(),
        };
        let note = h
            .store
            .new_post_tagged(&new, &["switchyard".to_string()])
            .unwrap()
            .id;
        let rows: Vec<(String, String)> = h
            .rows()
            .into_iter()
            .map(|row| (row.role, row.subject))
            .collect();
        assert_eq!(
            rows,
            vec![
                (ROLE.to_string(), format!("post:{note}")),
                ("switchyard".to_string(), format!("topic:{note}")),
            ]
        );
    }

    #[test]
    fn a_start_the_cap_holds_keeps_no_place_on_its_ticket_for_an_owners_note() {
        let h = harness("max_tokens_per_day = 100");
        h.jobs.use_tokens(Some(100));
        let t1 = ticket(&h.store, "one", &[]).id;
        h.post_on("surveyor", ROLE, t1);
        let [first] = h.tick().try_into().unwrap();
        // It ends unsettled with the cap used up: its restart is held.
        assert!(h.tick().is_empty());
        assert_eq!(h.row(first).end_reason, Some(EndReason::Unsettled));
        let held = h.rows()[1].clone();
        assert_eq!(held.state, ActivationState::Queued);
        let note = h.post_on("owner", ROLE, t1);
        let started = h.tick();
        let owners = h.rows()[2].clone();
        assert_eq!(owners.subject, format!("post:{note}"));
        assert_eq!(started, vec![owners.id]);
        assert_eq!(h.row(held.id).state, ActivationState::Queued);
    }

    #[test]
    fn an_event_during_a_restart_that_ends_unsettled_still_starts_a_follow_up() {
        let h = harness("");
        h.jobs.hold(true);
        let root = h.post("surveyor", ROLE, PostKind::Post, None);
        let [first] = h.tick().try_into().unwrap();
        h.jobs.hold(false);
        let [retry] = h.tick().try_into().unwrap();
        assert_eq!(h.row(retry).retry_of, Some(first));
        h.jobs.hold(true);
        h.post("surveyor", "", PostKind::Post, Some(root));
        assert!(waits_to_be_sent(&h.store, &h.row(retry)));
        h.jobs.hold(false);
        let [follow_up] = h.tick().try_into().unwrap();
        assert_eq!(h.row(retry).end_reason, Some(EndReason::Unsettled));
        assert_eq!(h.alerts().len(), 1);
        let follow_up = h.row(follow_up);
        assert_eq!(
            (follow_up.subject, follow_up.retry_of),
            (format!("topic:{root}"), None)
        );
    }

    #[test]
    fn a_park_activation_after_an_earlier_one_carries_the_new_posts_in_its_topic() {
        let h = harness("");
        let t1 = ticket(&h.store, "one", &[]).id;
        h.park(t1);
        let [first] = h.tick().try_into().unwrap();
        h.store.stop_activation(first).unwrap();
        h.tick();
        h.clock.advance(Duration::from_secs(60));
        let topic = h.store.old_park_root(t1).unwrap();
        let new = NewPost {
            sender: "owner".to_string(),
            addressee: None,
            kind: PostKind::Post,
            ticket: Some(t1),
            reply_to: Some(topic),
            body: "Resume it with the narrow fix.".to_string(),
        };
        h.store.new_post(&new).unwrap();
        let [second] = h.tick().try_into().unwrap();
        let brief = &h.jobs.started()[1].brief;
        assert!(brief.contains(&format!("Thread P-{topic}")), "{brief}");
        let line = brief
            .lines()
            .position(|line| line.contains("from owner") && line.ends_with("(new)"))
            .unwrap_or_else(|| panic!("{brief}"));
        assert!(brief.lines().nth(line + 1).unwrap().contains("narrow fix"));
        assert_eq!(h.row(second).subject, h.row(first).subject);
    }

    /// Run one owner's note to the role through to a settled end, its job
    /// reporting `usage`. Returns the activation's id.
    fn settled_run(h: &Harness, usage: Usage) -> i64 {
        h.jobs.use_usage(usage);
        let note = h.post("owner", ROLE, PostKind::Post, None);
        let [id] = h.tick().try_into().unwrap();
        h.post(ROLE, "", PostKind::Post, Some(note));
        h.tick();
        assert_eq!(h.row(id).end_reason, Some(EndReason::Settled));
        id
    }

    #[test]
    fn the_end_records_the_jobs_usage_wall_time_and_cost_and_null_for_what_it_lacks() {
        let h = harness("");
        let full = Usage {
            input_tokens: Some(8),
            output_tokens: Some(3_619),
            cache_read_tokens: Some(108_073),
            cache_write_tokens: Some(25_027),
            cost_usd: Some(0.25),
            cost_estimated: Some(false),
            cost_per_session: Some(true),
            duration_ms: Some(22_811),
            ..Usage::default()
        };
        let row = h.row(settled_run(&h, full));
        assert_eq!(
            (
                row.tokens_in,
                row.cache_read,
                row.cache_write,
                row.tokens_out
            ),
            (Some(8), Some(108_073), Some(25_027), Some(3_619))
        );
        assert_eq!(row.wall_ms, Some(22_811));
        assert_eq!(
            (row.cost_usd, row.cost_per_session),
            (Some(0.25), Some(true))
        );
        let bare = h.row(settled_run(&h, Usage::default()));
        assert_eq!(
            (
                bare.tokens_in,
                bare.cache_read,
                bare.cache_write,
                bare.tokens_out
            ),
            (None, None, None, None)
        );
        assert_eq!((bare.wall_ms, bare.cost_usd), (None, None));
        let [today] = h.store.cost_days(&[ROLE], 1).unwrap().try_into().unwrap();
        assert_eq!(today.activations, 2);
        assert_eq!((today.tokens_in, today.wall_ms), (Some(8), Some(22_811)));
        // The run that gave no cost is counted, not read as zero.
        assert_eq!((today.cost_usd, today.cost_missing), (Some(0.25), 1));
    }

    /// P-467: a resumed run on Claude Code reports its session's cost so
    /// far, and a run on any other harness its own. Either way the cost
    /// table counts the session once.
    #[test]
    fn the_cost_table_counts_a_session_resumed_once_once_whichever_shape_its_cost_has() {
        for (cumulative, first, second) in [(true, 0.10, 0.25), (false, 0.10, 0.15)] {
            let h = harness("");
            let usage = |cost| Usage {
                cost_usd: Some(cost),
                cost_per_session: Some(cumulative),
                ..Usage::default()
            };
            let earlier = settled_run(&h, usage(first));
            h.jobs.use_usage(usage(second));
            let note = h.post("owner", ROLE, PostKind::Post, None);
            let [later] = h.tick().try_into().unwrap();
            crate::store::testing::set_resumed(&h.store, later, earlier);
            h.post(ROLE, "", PostKind::Post, Some(note));
            h.tick();
            let [today] = h.store.cost_days(&[ROLE], 1).unwrap().try_into().unwrap();
            let cost = today.cost_usd.unwrap();
            assert!(
                (cost - 0.25).abs() < 1e-9,
                "cumulative {cumulative}: {cost}"
            );
            assert_eq!(today.cost_missing, 0);
        }
    }

    /// A run in the middle of a resume chain that recorded no cost neither
    /// counts as zero nor hides the earlier total: the session is its latest
    /// figure, and the run with none is counted as missing.
    #[test]
    fn the_cost_table_counts_a_resumed_session_once_across_a_run_with_no_cost() {
        for last in [0.25, 0.30] {
            let h = harness("");
            let usage = |cost: Option<f64>| Usage {
                cost_usd: cost,
                cost_per_session: Some(true),
                ..Usage::default()
            };
            let mut earlier = settled_run(&h, usage(Some(0.10)));
            for cost in [None, Some(last)] {
                h.jobs.use_usage(usage(cost));
                let note = h.post("owner", ROLE, PostKind::Post, None);
                let [later] = h.tick().try_into().unwrap();
                crate::store::testing::set_resumed(&h.store, later, earlier);
                h.post(ROLE, "", PostKind::Post, Some(note));
                h.tick();
                earlier = later;
            }
            let [today] = h.store.cost_days(&[ROLE], 1).unwrap().try_into().unwrap();
            let cost = today.cost_usd.unwrap();
            assert!((cost - last).abs() < 1e-9, "{last}: {cost}");
            assert_eq!((today.activations, today.cost_missing), (3, 1));
        }
    }

    /// A fresh conversation with no cost, followed by its cumulative resume,
    /// adds the resume's whole figure: the older conversation's total is not
    /// taken off it.
    #[test]
    fn the_cost_table_stops_at_a_fresh_conversation() {
        let h = harness("");
        let usage = |cost: Option<f64>| Usage {
            cost_usd: cost,
            cost_per_session: Some(true),
            ..Usage::default()
        };
        let old = settled_run(&h, usage(Some(0.10)));
        let mut earlier = old;
        for (cost, resumes) in [(None, false), (Some(0.25), true)] {
            h.jobs.use_usage(usage(cost));
            let note = h.post("owner", ROLE, PostKind::Post, None);
            let [later] = h.tick().try_into().unwrap();
            if resumes {
                crate::store::testing::set_resumed(&h.store, later, earlier);
            } else {
                crate::store::testing::set_follows(&h.store, later, earlier);
            }
            h.post(ROLE, "", PostKind::Post, Some(note));
            h.tick();
            earlier = later;
        }
        let [today] = h.store.cost_days(&[ROLE], 1).unwrap().try_into().unwrap();
        let cost = today.cost_usd.unwrap();
        assert!((cost - 0.35).abs() < 1e-9, "{cost}");
        assert_eq!(today.cost_missing, 1);
    }

    /// A resumed run whose record has no cost and no cost shape is counted as
    /// missing; it does not fail the table.
    #[test]
    fn the_cost_table_counts_a_resumed_run_with_no_cost_or_shape_as_missing() {
        let h = harness("");
        let earlier = settled_run(
            &h,
            Usage {
                cost_usd: Some(0.10),
                cost_per_session: Some(true),
                ..Usage::default()
            },
        );
        h.jobs.use_usage(Usage::default());
        let note = h.post("owner", ROLE, PostKind::Post, None);
        let [later] = h.tick().try_into().unwrap();
        crate::store::testing::set_resumed(&h.store, later, earlier);
        h.post(ROLE, "", PostKind::Post, Some(note));
        h.tick();
        let [today] = h.store.cost_days(&[ROLE], 1).unwrap().try_into().unwrap();
        assert_eq!((today.cost_usd, today.cost_missing), (Some(0.10), 1));
    }

    /// Section 9, journal use: lines per activation, and the activations
    /// that wrote none, by the day they ended.
    #[test]
    fn the_cost_table_counts_journal_lines_and_the_activations_that_wrote_none() {
        let mut h = harness("");
        let wrote = settled_run(&h, Usage::default());
        settled_run(&h, Usage::default());
        let (spare, _) = crate::store::testing::store();
        let store = std::mem::replace(&mut h.store, spare);
        h.store = store.with_activation(wrote, ROLE);
        h.store
            .add_journal("held: surveyor owes the scope", None)
            .unwrap();
        h.store.add_journal("rejected the retry", None).unwrap();
        let [today] = h.store.cost_days(&[ROLE], 1).unwrap().try_into().unwrap();
        assert_eq!(
            (today.activations, today.journal_lines, today.journal_none),
            (2, 2, 1)
        );
    }

    #[test]
    fn the_cost_table_counts_stamped_unprompted_notes_splits_misses_and_shows_the_session_day() {
        let mut h = harness("");
        h.jobs.hold(true);
        h.post("surveyor", ROLE, PostKind::Post, None);
        let [id] = h.tick().try_into().unwrap();
        let unstamped = h.post(ROLE, "surveyor", PostKind::Post, None);
        let (spare, _) = crate::store::testing::store();
        let store = std::mem::replace(&mut h.store, spare);
        h.store = store.with_activation(id, ROLE);
        let stamped = h.post(ROLE, "surveyor", PostKind::Post, None);
        h.post(ROLE, "", PostKind::Post, Some(unstamped));
        // A post another sender writes is never stamped with this activation.
        h.post("surveyor", ROLE, PostKind::Post, None);
        h.store
            .add_miss(stamped, "context", ROLE, "missed the ruling")
            .unwrap();
        h.store
            .add_miss(stamped, "commitment", "surveyor", "said it would")
            .unwrap();
        let day = h.store.last_days(1).unwrap().remove(0);
        h.store
            .record_session_day(&SessionDay {
                role: ROLE.to_string(),
                day: day.clone(),
                tokens_in: 10,
                cache_read: 20,
                cache_write: 30,
                tokens_out: 40,
                wall_ms: 50,
                turns: 6,
                recorded_by: ROLE.to_string(),
                recorded_at: crate::types::Timestamp(0),
                cost_usd: Some(1.5),
            })
            .unwrap();
        let [today] = h.store.cost_days(&[ROLE], 1).unwrap().try_into().unwrap();
        assert_eq!(today.day, day);
        assert_eq!(today.unprompted_notes, 1);
        assert_eq!((today.misses_by_role, today.misses_by_others), (1, 1));
        let session = today.session.unwrap();
        assert_eq!((session.turns, session.cost_usd), (6, Some(1.5)));
    }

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
                alert.body.starts_with("CI has been queued for "),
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
                    .contains("Flywheel: the box needs hands One ticket waits."),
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

    // R15: sessions, boundary prompts and headlines (roles.md section 10).

    impl Harness {
        /// Write from activation `id`'s token, as yardd serves its calls;
        /// `None` writes as nobody's.
        fn writing(&mut self, id: Option<i64>) {
            let (spare, _) = crate::store::testing::store();
            let store = std::mem::replace(&mut self.store, spare).without_activation();
            self.store = match id {
                Some(id) => store.with_activation(id, ROLE),
                None => store,
            };
        }

        /// The role's decision on `ticket`, addressed to surveyor.
        fn decide(&self, ticket: TicketId, body: &str) -> i64 {
            let new = NewPost {
                sender: ROLE.to_string(),
                addressee: Some("surveyor".to_string()),
                kind: PostKind::Decision,
                ticket: Some(ticket),
                reply_to: None,
                body: format!("A ruling\n{body}"),
            };
            self.store.new_post(&new).unwrap().id
        }

        /// A park on `ticket` that ends `settled`: its activation's id.
        fn settled_park(&self, ticket: TicketId) -> i64 {
            self.jobs.hold(true);
            self.park(ticket);
            let [id] = self.tick().try_into().unwrap();
            self.store
                .append_event(ticket, "unparked", &json!({}))
                .unwrap();
            self.jobs.hold(false);
            self.tick();
            assert_eq!(self.row(id).end_reason, Some(EndReason::Settled));
            id
        }

        /// End every running activation: each ticket in `tickets` is
        /// unparked first, so its park settles.
        fn end_all(&self, tickets: &[TicketId]) {
            for ticket in tickets {
                self.store
                    .append_event(*ticket, "unparked", &json!({}))
                    .unwrap();
            }
            self.jobs.hold(false);
            self.tick();
        }

        /// A new park on `ticket` started now, held running: the prompt of
        /// its resumed session.
        fn resumed_park(&self, ticket: TicketId) -> String {
            let before = self.jobs.resumed().len();
            self.park(ticket);
            self.jobs.hold(true);
            let [_] = self.tick().try_into().unwrap();
            let resumed = self.jobs.resumed();
            assert_eq!(resumed.len(), before + 1, "not resumed");
            resumed.last().unwrap().1.clone()
        }
    }

    /// The text of the part `name` of a prompt or brief: from its heading
    /// to the next.
    fn section<'a>(text: &'a str, name: &str) -> &'a str {
        let head = format!("## {name}\n\n");
        let Some(at) = text.find(&head) else {
            return "";
        };
        let body = &text[at + head.len()..];
        &body[..body.find("\n## ").map_or(body.len(), |end| end + 1)]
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

    // R16: compaction with state put back (roles.md section 10).

    impl Harness {
        /// The alerts `yardd` wrote to the role, body and detail.
        fn role_alerts(&self) -> Vec<String> {
            let filter = PostFilter {
                addressee: ROLE,
                after: 0,
                kind: Some(PostKind::Alert),
                open_questions: false,
            };
            self.store
                .read_posts(&filter)
                .unwrap()
                .into_iter()
                .filter(|post| post.sender == "yardd" && post.addressee == ROLE)
                .map(|post| format!("{}\n\n{}", post.body, post.detail.unwrap_or_default()))
                .collect()
        }

        /// `yard activation restore` for `id`, recording `mark`.
        fn restore(&self, id: i64, mark: &str) -> String {
            let hook = json!({"before": 160000, "after": 20000, "mark": mark});
            let (text, shown_seq, hash) = restore(&self.store, &self.config, id).unwrap();
            restored(&self.store, id, &hook, shown_seq, Some(&hash)).unwrap();
            text
        }

        /// The brief `id` would get from the store as it is now.
        fn fresh(&self, id: i64) -> crate::brief::Brief {
            let row = self.row(id);
            let charter = self.config.role(ROLE).charter.unwrap();
            let subject = Subject::parse(&row.subject).unwrap();
            brief_of(&self.store, &self.config, ROLE, &charter, subject).unwrap()
        }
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

    mod compaction;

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
            wait_helper(&h.store, &h.jobs, helper.id, ROLE, &mut || false).unwrap()
        }

        #[test]
        fn an_activation_starts_a_helper_of_its_own_with_no_token() {
            let (h, id) = running();
            let helper = run(&h, "model-a").unwrap();
            assert_eq!(helper.parent, id);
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
            let error =
                wait_helper(&h.store, &h.jobs, helper.id, "surveyor", &mut || false).unwrap_err();
            assert!(error.contains("not surveyor's"), "{error}");
            // A job that is not a helper is no helper to wait for.
            let error =
                wait_helper(&h.store, &h.jobs, JobId(999), ROLE, &mut || false).unwrap_err();
            assert!(error.contains("no helper job 999"), "{error}");
        }

        #[test]
        fn a_waiter_that_leaves_stops_waiting_and_the_helper_runs_on() {
            let (h, _) = running();
            let helper = run(&h, "model-a").unwrap();
            let error = wait_helper(&h.store, &h.jobs, helper.id, ROLE, &mut || true).unwrap_err();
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
