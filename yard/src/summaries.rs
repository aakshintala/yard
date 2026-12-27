//! `yardd`'s summary engine (`docs/design/console-api.md`, Summarise; ticket
//! 17). On each tick it starts the summary jobs the owner's presses queued,
//! stops a running one whose reported use reaches its reserve, and ends each
//! one whose job ended: a job that succeeded stores its text as the thread's
//! summary, and any other end leaves the stored summary as it was. A job
//! runs with its reserve as a hard token limit, which its supervisor stops
//! it at. A job whose launch errored is stopped, and holds its topic's
//! fence until the stop is confirmed: by its worker, or by
//! [`machine_gone`] once the worker's lease has ended. What a press starts
//! and what a job is charged are the store's rules ([`Store::press_summary`],
//! [`Store::end_summary_job`]).

use std::time::Duration;

use crate::config::Config;
use crate::ports::job_runner::{JobHandle, JobKind, JobRunner, JobSpec, JobState};
use crate::service::Shared;
use crate::store::{PostKind, QuestionBody, Store, StoreError, SummaryEnd, SummaryJob, TicketKind};
use crate::types::{TicketId, Tier};

/// The most bytes of posts a summary job is sent: the root and the newest
/// posts that fit.
const BRIEF_MAX_BYTES: usize = 48 * 1024;

/// Why a job whose stop was never confirmed failed once its machine was
/// gone past its lease (console-api.md, Summarise).
pub(crate) const MACHINE_GONE: &str = "the summary's machine stopped answering; press again";

/// One pass over the queued and running summary jobs. A job that cannot be
/// read is logged and left for the next tick.
pub(crate) fn tick(store: &Store, config: &Config, jobs: &dyn JobRunner) -> Result<(), StoreError> {
    for job in store.live_summary_jobs()? {
        let done = match (job.running, &job.stopping) {
            (true, Some(why)) => stop_unlaunched(store, jobs, &job, why),
            (true, None) => watch(store, jobs, &job),
            (false, _) => start(store, config, jobs, &job),
        };
        if let Err(error) = done {
            eprintln!("yardd: summary job {}: {error}", job.id);
        }
    }
    Ok(())
}

/// `[service] host` is not connected at `now`: once its lease has ended
/// plus `yard host forget`'s 60 s, a stop never confirmed counts as
/// confirmed, since the host's supervisors have stopped their jobs by then.
pub(crate) fn host_down(store: &Store, config: &Config, shared: &Shared, now: i64) {
    let host = &config.service.host;
    let grace = crate::service::hosts::FORGET_GRACE_MS;
    if config.remote(host)
        && now >= crate::service::hosts::lease_end(config, shared, host) + grace
        && let Err(error) = machine_gone(store)
    {
        eprintln!("yardd: summaries: {error}");
    }
}

/// End each summary job whose stop is not yet confirmed, or whose launch
/// left no handle, called once
/// `[service] host`'s worker has been gone past its lease plus 60 s, as
/// `yard host forget` waits: its supervisor stopped the job when the lease
/// ended, so it no longer runs. Each fails with [`MACHINE_GONE`], which
/// releases its topic's fence.
pub(crate) fn machine_gone(store: &Store) -> Result<(), StoreError> {
    for job in store.live_summary_jobs()? {
        // A row marked running with no handle and no stopping mark is a
        // launch yardd was interrupted in: its reply is as lost as an errored one.
        if job.running && (job.stopping.is_some() || job.handle.is_none()) {
            store.end_summary_job(job.id, &SummaryEnd::Failed(MACHINE_GONE.into()), None)?;
        }
    }
    Ok(())
}

/// The job's prompt: the thread's posts, oldest first, the root always and
/// as many of the newest replies as fit in [`BRIEF_MAX_BYTES`], and the
/// newest post the summary can say it read in full.
pub(crate) struct Brief {
    pub(crate) text: String,
    /// `upto` when the newest post is in the brief whole; otherwise the
    /// root's id, so the summary is not taken for current.
    pub(crate) covered: i64,
}

pub(crate) fn brief(store: &Store, topic: i64, upto: i64) -> Result<Brief, StoreError> {
    let topic = store.topic(topic)?;
    let entry = |post: &crate::store::Post| {
        let text = match post.kind {
            PostKind::Question => QuestionBody::parse(&post.body)
                .map(|question| question_text(&question))
                .unwrap_or_else(|_| post.body.clone()),
            _ => post.body.clone(),
        };
        let kind = serde_json::to_value(post.kind)
            .ok()
            .and_then(|kind| kind.as_str().map(str::to_string))
            .unwrap_or_default();
        format!("### {} ({kind})\n\n{text}\n\n", post.sender)
    };
    let mut root = entry(&topic.root);
    let root_whole = root.len() <= BRIEF_MAX_BYTES;
    if !root_whole {
        root = crate::store::cut(&root, BRIEF_MAX_BYTES);
    }
    let mut budget = BRIEF_MAX_BYTES.saturating_sub(root.len());
    let mut newest = Vec::new();
    let posts = || {
        topic
            .replies
            .iter()
            .filter(|post| post.kind != PostKind::Event && !post.turn && post.id <= upto)
    };
    for post in posts().collect::<Vec<_>>().into_iter().rev() {
        let entry = entry(post);
        if entry.len() > budget {
            break;
        }
        budget -= entry.len();
        newest.push(entry);
    }
    let left_out = posts().count() - newest.len();
    // A post left out whole at the newest end, or a root cut short, leaves
    // the summary short of `upto`: it is not current and a press runs again.
    let covered = if root_whole && (!newest.is_empty() || posts().next().is_none()) {
        upto
    } else {
        topic.root.id
    };
    let mut text = root;
    if left_out > 0 {
        text.push_str(&format!("({left_out} earlier posts are left out.)\n\n"));
    }
    text.extend(newest.into_iter().rev());
    Ok(Brief { text, covered })
}

/// A question as the model reads it: its title, context, each option with
/// its arguments, and the recommendation.
fn question_text(question: &QuestionBody) -> String {
    let mut text = question.title.clone();
    if !question.context.is_empty() {
        text.push_str("\n\nContext:");
        for fact in &question.context {
            text.push_str(&format!("\n- {fact}"));
        }
    }
    for option in &question.options {
        let mark = if option.recommended {
            " (recommended)"
        } else {
            ""
        };
        text.push_str(&format!(
            "\n\nOption {}: {}{mark}",
            option.key, option.label
        ));
        for paragraph in &option.body {
            text.push_str(&format!("\n{paragraph}"));
        }
        for (label, points) in [("For", &option.for_), ("Against", &option.against)] {
            for point in points.iter().flatten() {
                text.push_str(&format!("\n- {label}: {point}"));
            }
        }
    }
    if !question.recommendation.is_empty() {
        text.push_str(&format!("\n\nRecommendation: {}", question.recommendation));
    }
    text
}

/// Mark `job` running and start its model job on the `summarise` step.
fn start(
    store: &Store,
    config: &Config,
    jobs: &dyn JobRunner,
    job: &SummaryJob,
) -> Result<(), String> {
    let failed = |why: String| {
        store
            .end_summary_job(job.id, &SummaryEnd::Failed(why), None)
            .map_err(|error| error.to_string())
    };
    let Brief { text, covered } = match brief(store, job.topic, job.upto) {
        Ok(brief) => brief,
        Err(error) => return failed(format!("its brief could not be built: {error}")),
    };
    if covered != job.upto {
        store
            .set_summary_upto(job.id, covered)
            .map_err(|error| error.to_string())?;
    }
    let key = job.job_key();
    store
        .mark_summary_running(job.id, &key)
        .map_err(|error| error.to_string())?;
    let spec = JobSpec {
        edit: false,
        // No ticket: the key and order name ticket 0 (`SummaryJob::job_key`).
        ticket: TicketId(0),
        ticket_kind: TicketKind::Task,
        kind: JobKind::Summarise,
        worktree: config.jobs.state.clone(),
        brief: text,
        revision: 0,
        findings: Vec::new(),
        authors: Vec::new(),
        family_preference: None,
        builder: None,
        // The step's small list: a summary is a small job.
        tier: Tier::Small,
        repair: None,
        check_log: None,
        conflict: None,
        merge_review: None,
        activation: None,
        docs: String::new(),
        not_harness: Vec::new(),
        token: None,
        quota: Default::default(),
        head: None,
        slot: None,
        command: None,
        builds: None,
        models: None,
        lane: Default::default(),
        // Its supervisor stops it at its reserve, between `yardd`'s reads.
        token_limit: Some(job.reserve),
        build_only: false,
        failed_first: Vec::new(),
        compare_base: false,
    };
    match jobs.start(&key, &spec) {
        Ok(handle) => store
            .set_summary_handle(job.id, &handle.0)
            .map_err(|error| error.to_string()),
        Err(error) => {
            // The worker may have started it and only its reply was lost.
            let why = format!("the job could not start: {error}");
            store
                .set_summary_stopping(job.id, &why)
                .map_err(|error| error.to_string())?;
            stop_unlaunched(store, jobs, job, &why)
        }
    }
}

/// Stop `job`, whose launch errored with `why`, and end it failed once the
/// stop is confirmed. A launch on its way starts nothing once its key is
/// stopped. Until the stop is confirmed the row stays running and marked
/// stopping, so the topic's one-job fence holds and a press joins it: each
/// tick tries the stop again.
fn stop_unlaunched(
    store: &Store,
    jobs: &dyn JobRunner,
    job: &SummaryJob,
    why: &str,
) -> Result<(), String> {
    jobs.stop(&job.job_key())
        .map_err(|stop| format!("stopping the job that failed to start ({why}): {stop}"))?;
    store
        .end_summary_job(job.id, &SummaryEnd::Failed(why.to_string()), None)
        .map_err(|error| error.to_string())
}

/// End `job` when its job ended; stop it and end it failed when its
/// reported use reached its reserve.
fn watch(store: &Store, jobs: &dyn JobRunner, job: &SummaryJob) -> Result<(), String> {
    let key = job.job_key();
    let handle = match &job.handle {
        Some(handle) => Some(JobHandle(handle.clone())),
        None => jobs.find(&key).map_err(|error| error.to_string())?,
    };
    let end = |end: SummaryEnd, tokens: Option<u64>| {
        store
            .end_summary_job(job.id, &end, tokens)
            .map_err(|error| error.to_string())
    };
    // Marked running but never started: the start crashed.
    let Some(handle) = handle else {
        jobs.stop(&key).map_err(|error| error.to_string())?;
        return end(SummaryEnd::Failed("the job never started".into()), None);
    };
    let state = jobs
        .wait_for(&handle, Duration::ZERO)
        .map_err(|error| error.to_string())?;
    let Some(state) = state else {
        let used = jobs
            .reported_tokens(&handle)
            .map_err(|error| error.to_string())?;
        if let Some(used) = used.filter(|used| *used >= job.reserve) {
            jobs.stop(&key).map_err(|error| error.to_string())?;
            // A turn can report between the snapshot and the stop taking
            // effect: the day is charged the total once stopped.
            let used = jobs
                .reported_tokens(&handle)
                .map_err(|error| error.to_string())?
                .map_or(used, |after| after.max(used));
            let why = format!(
                "stopped: it used {used} tokens, reaching its reserve of {}",
                job.reserve
            );
            return end(SummaryEnd::Failed(why), Some(used));
        }
        return Ok(());
    };
    let result = jobs.result(&handle).map_err(|error| error.to_string())?;
    let summary = match state {
        // The job ended between polls past its reserve: it overspent, so its
        // text is not stored, and it is charged what it used.
        JobState::Succeeded => match (result.tokens, written(&result.log)) {
            (Some(used), _) if used >= job.reserve => SummaryEnd::Failed(format!(
                "it used {used} tokens, reaching its reserve of {}",
                job.reserve
            )),
            (_, Some(text)) => SummaryEnd::Wrote(text),
            (_, None) => SummaryEnd::Failed("the job wrote no summary".into()),
        },
        // Its supervisor stopped it at its token limit, the reserve.
        _ => match result.tokens {
            Some(used) if used >= job.reserve => SummaryEnd::Failed(format!(
                "stopped: it used {used} tokens, reaching its reserve of {}",
                job.reserve
            )),
            _ => SummaryEnd::Failed("the job failed".into()),
        },
    };
    end(summary, result.tokens)
}

/// The summary in the job's final text at `log`: its lines but a closing
/// `STATUS:` line, trimmed; `None` when that leaves nothing.
fn written(log: &str) -> Option<String> {
    let text = std::fs::read_to_string(log).ok()?;
    let mut text = text.trim_end();
    if let Some((before, last)) = text.rsplit_once('\n')
        && last.trim_start().starts_with("STATUS:")
    {
        text = before;
    } else if text.trim_start().starts_with("STATUS:") {
        text = "";
    }
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

#[cfg(test)]
mod tests;
