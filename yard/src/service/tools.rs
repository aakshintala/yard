//! The deployer (`docs/design/worker.md`, section 9): sends the newest
//! tools deploy to each connected worker that keeps versions and is behind,
//! raises each `tools_failed` as an alert, and posts the deploy's note once
//! every host answered or after [`NOTE_AFTER`].

use crate::StoreConfig;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::config::Config;
use crate::ports::job_runner::remote::Workers;
use crate::store::{
    NewPost, PostKind, Store, StoreError, ToolsMove, ToolsWanted, YARDD, fit_template,
};
use crate::worker::protocol::Message;

/// How long a deploy waits for hosts before its note names those that did
/// not answer.
pub(crate) const NOTE_AFTER: Duration = Duration::from_secs(5 * 60);

/// How often the deployer looks.
pub(crate) const TICK: Duration = Duration::from_secs(2);

/// The note lists this many old-version jobs, then counts the rest.
const LISTED: usize = 30;

/// Reads the title and body of the merged PR that made a commit: the repo,
/// the PR's number when known, and the commit.
pub(crate) type PrText = Box<dyn Fn(&str, Option<i64>, &str) -> Option<(String, String)> + Send>;

pub(crate) struct Deployer {
    pub(crate) config: crate::config::Live,
    pub(crate) workers: Arc<Workers>,
    round: Option<Round>,
    pr_text: PrText,
}

/// The newest deploy, as this `yardd` has seen it go out.
struct Round {
    n: i64,
    since: Instant,
    /// Each host's answer: the version it installed, or why it failed.
    answered: BTreeMap<String, Result<String, String>>,
}

impl Deployer {
    pub(crate) fn new(config: impl Into<crate::config::Live>, workers: Arc<Workers>) -> Deployer {
        Deployer {
            config: config.into(),
            workers,
            round: None,
            pr_text: Box::new(|_, _, _| None),
        }
    }

    /// Read each deploy's PR title and body with `pr_text`.
    pub(crate) fn with_pr_text(mut self, pr_text: PrText) -> Deployer {
        self.pr_text = pr_text;
        self
    }

    /// Run until `yardd` is killed.
    pub(crate) fn run(mut self) {
        loop {
            let pass = Store::open_configured(
                &self.config.get(),
                Arc::new(crate::ports::clock::SystemClock),
            )
            .and_then(|store| self.pass(&store, Instant::now()));
            if let Err(error) = pass {
                eprintln!("yardd: deploying tools: {error}");
            }
            std::thread::sleep(TICK);
        }
    }

    /// One look: send, read answers, and post the note when it is due.
    pub(crate) fn pass(&mut self, store: &Store, now: Instant) -> Result<(), StoreError> {
        let Some(tools) = self.config.get().tools.clone() else {
            return Ok(());
        };
        // A yardd whose deploy is not confirmed only answers (worker.md,
        // section 9a); what waits here is sent once it is.
        if store.unconfirmed_deploy()?.is_some() {
            return Ok(());
        }
        if let Err(error) = settle_moves(store, &self.config.get(), &self.workers) {
            eprintln!("yardd: settling a tools move: {error}");
        }
        let Some(newest) = store.newest_tools()? else {
            return Ok(());
        };
        if self.round.as_ref().is_none_or(|round| round.n != newest.n) {
            // A deploy a newer one replaced, here or before a restart of
            // `yardd`, still gets its record and its note.
            self.settle_older(store, newest.n, now)?;
            self.round = Some(Round::new(newest.n, now));
        }
        let Some(round) = self.round.as_mut() else {
            return Ok(());
        };
        let notify = self.config.get().tools_notify();
        let mut unpinned = BTreeSet::new();
        for connection in self.workers.connections() {
            let host = connection.host.clone();
            for answer in connection.take_answers() {
                match answer {
                    Message::ToolsOk { n, version } if n as i64 == round.n => {
                        round.answered.insert(host.clone(), Ok(version));
                    }
                    Message::ToolsFailed { n, sha, reason } => {
                        let body = format!(
                            "Tools deploy {n} ({sha}) failed on {host}: {reason}. \
                             Its jobs keep the version they started with.",
                            host = crate::config::shown_host(&host)
                        );
                        for role in &notify {
                            post(store, PostKind::Alert, role, None, &body)?;
                        }
                        if n as i64 == round.n {
                            round.answered.insert(host.clone(), Err(reason));
                        }
                    }
                    _ => {}
                }
            }
            let held = connection.tools();
            if !held.pinned {
                unpinned.insert(host);
                continue;
            }
            match &held.at {
                Some(at) if at.n as i64 >= round.n => {
                    round
                        .answered
                        .entry(host)
                        .or_insert_with(|| Ok(at.version.clone()));
                }
                _ if held.sent == Some(newest.n as u64) => {}
                _ => {
                    if let Err(error) = connection.send_tools(
                        &newest.repo,
                        &newest.sha,
                        newest.n as u64,
                        &tools.forbid,
                    ) {
                        eprintln!(
                            "yardd: sending tools deploy {} to {host}: {error}",
                            newest.n
                        );
                    }
                }
            }
        }
        if store.tools_noted(newest.n)? {
            return Ok(());
        }
        let waiting: Vec<String> = self
            .config
            .get()
            .hosts
            .keys()
            .filter(|host| self.config.get().remote(host))
            .filter(|host| !unpinned.contains(*host) && !round.answered.contains_key(*host))
            .cloned()
            .collect();
        if !waiting.is_empty() && now.duration_since(round.since) < NOTE_AFTER {
            return Ok(());
        }
        let body = note(store, &self.pr_text, &newest, round, &waiting, None)?;
        store.atomically(|| {
            for role in &notify {
                post(store, PostKind::Post, role, newest.ticket, &body)?;
            }
            store.note_tools(newest.n, &waiting)
        })
    }
}

impl Round {
    fn new(n: i64, since: Instant) -> Round {
        Round {
            n,
            since,
            answered: BTreeMap::new(),
        }
    }
}

impl Deployer {
    /// Post the note of each deploy older than `newest` that has none,
    /// naming the hosts that had not answered it when deploy `newest`
    /// replaced it.
    fn settle_older(&mut self, store: &Store, newest: i64, now: Instant) -> Result<(), StoreError> {
        let unpinned: BTreeSet<String> = self
            .workers
            .connections()
            .into_iter()
            .filter(|connection| !connection.tools().pinned)
            .map(|connection| connection.host.clone())
            .collect();
        let notify = self.config.get().tools_notify();
        for old in store.tools_unnoted_before(newest)? {
            let round = match self.round.take() {
                Some(round) if round.n == old.n => round,
                _ => Round::new(old.n, now),
            };
            let waiting: Vec<String> = self
                .config
                .get()
                .hosts
                .keys()
                .filter(|host| self.config.get().remote(host))
                .filter(|host| !unpinned.contains(*host) && !round.answered.contains_key(*host))
                .cloned()
                .collect();
            let body = note(store, &self.pr_text, &old, &round, &waiting, Some(newest))?;
            store.atomically(|| {
                for role in &notify {
                    post(store, PostKind::Post, role, old.ticket, &body)?;
                }
                store.note_tools(old.n, &waiting)
            })?;
        }
        Ok(())
    }
}

fn post(
    store: &Store,
    kind: PostKind,
    to: &str,
    ticket: Option<crate::types::TicketId>,
    body: &str,
) -> Result<(), StoreError> {
    store.new_post(&NewPost {
        sender: YARDD.to_string(),
        addressee: Some(to.to_string()),
        kind,
        ticket,
        reply_to: None,
        body: body.to_string(),
    })?;
    Ok(())
}

/// The text of a PR body's `## For running work` section, if it has one.
pub(crate) fn for_running_work(body: &str) -> Option<String> {
    let mut lines = body
        .lines()
        .skip_while(|line| line.trim() != "## For running work");
    lines.next()?;
    let text: Vec<&str> = lines.take_while(|line| !line.starts_with("## ")).collect();
    let text = text.join("\n").trim().to_string();
    (!text.is_empty()).then_some(text)
}

/// The deploy's note: what it is, what running work should do, who did not
/// answer, and which jobs run older tools.
/// `superseded` is the deploy that replaced this one before the note was due.
fn note(
    store: &Store,
    pr_text: &PrText,
    wanted: &ToolsWanted,
    round: &Round,
    waiting: &[String],
    superseded: Option<i64>,
) -> Result<String, StoreError> {
    let short = &wanted.sha[..wanted.sha.len().min(12)];
    // The merged pull request's own title and body; when it cannot be read,
    // the title of the ticket that made it, and no claim about its section.
    let pr = pr_text(&wanted.repo, wanted.pr, &wanted.sha);
    let title = match (&pr, wanted.ticket) {
        (Some((title, _)), _) => title.clone(),
        (None, Some(ticket)) => store.ticket(ticket)?.title,
        (None, None) => format!("deployed by {}", wanted.by),
    };
    let number = wanted.pr.map(|pr| format!(" (#{pr})")).unwrap_or_default();
    let mut lines = vec![format!(
        "Tools deploy {} at {short}: {title}{number}",
        wanted.n
    )];
    lines.push(match &pr {
        Some((_, body)) => match for_running_work(body) {
            Some(text) => format!("For running work:\n{text}"),
            None => "For running work: no `## For running work` section.".to_string(),
        },
        None => "For running work: the pull request could not be read, so its \
                 `## For running work` section is not quoted here."
            .to_string(),
    });
    lines.push(match (waiting, superseded) {
        ([], _) => "Every host answered.".to_string(),
        (hosts, None) => format!(
            "Not answered after {} min: {}",
            NOTE_AFTER.as_secs() / 60,
            hosts.join(", ")
        ),
        (hosts, Some(by)) => format!(
            "Not answered before deploy {by} replaced it: {}",
            hosts.join(", ")
        ),
    });
    // A job is on an older version when its version is not the one its host
    // installed for this deploy. On a host that has not answered, a version
    // is named by its commit alone, so its job is older when its version is
    // not this commit's name (one named with a `delegate` hash, from before
    // `delegate` left yard, is older too).
    let older: Vec<_> = store
        .unfinished_pinned_jobs()?
        .into_iter()
        .filter(|job| match round.answered.get(&job.host) {
            Some(Ok(version)) => &job.version != version,
            _ => job.version != short,
        })
        .collect();
    if older.is_empty() {
        lines.push("No running job is on an older version.".to_string());
    } else {
        lines.push(format!("Jobs on an older version ({}):", older.len()));
        for job in older.iter().take(LISTED) {
            lines.push(format!(
                "- job {} on ticket {} ({}): {}",
                job.job.0, job.ticket.0, job.host, job.version
            ));
        }
        if older.len() > LISTED {
            lines.push(format!("... and {} more", older.len() - LISTED));
        }
    }
    let unpinned = store.unpinned_harnesses()?;
    if !unpinned.is_empty() {
        lines.push(format!(
            "Skills not pinned for running jobs of: {}",
            unpinned.join(", ")
        ));
    }
    Ok(lines.join("\n"))
}

/// `yard tools deploy <sha>`: ask for a deploy of a commit on the tools
/// repo's base branch.
pub(crate) fn deploy(
    store: &Store,
    config: &Config,
    lanes: &dyn super::Lanes,
    sha: &str,
    by: &str,
) -> Result<crate::cli::Output, crate::cli::CliError> {
    use crate::cli::CliError;
    let Some(tools) = &config.tools else {
        return Err(CliError::Service(
            "yard.toml has no [tools], so nothing deploys".to_string(),
        ));
    };
    // The whole hash: an abbreviation names a version by its own few
    // characters, so the same commit deployed by its full hash later would
    // be another version, and a short one can be ambiguous in a host's clone.
    if !matches!(sha.len(), 40 | 64) || !sha.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(CliError::Service(format!(
            "{sha:?} is not a full commit hash: give all 40 hex characters"
        )));
    }
    if !lanes.commit_on_base(&tools.repo, sha)? {
        return Err(CliError::Service(format!(
            "{sha} is not on {}'s base branch: deploy a merged commit",
            tools.repo
        )));
    }
    let n = store.want_tools(&tools.repo, sha, None, None, by)?;
    Ok(output(
        serde_json::json!({"n": n, "repo": tools.repo, "sha": sha}),
        format!(
            "tools deploy {n}: {} at {sha}; workers install it now",
            tools.repo
        ),
    ))
}

/// Where [`retool_staged`] is, for a test that must see one retool wait on
/// another.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stage {
    /// Found the one move at a time held by another retool, and waits for it.
    Blocked,
    /// Holding it.
    Holding,
}

/// `yard job retool`: move a running job to another tools version on its
/// host, append `tools.changed`, and report to the chief of staff when another
/// name moved it.
pub(crate) fn retool(
    store: &Store,
    config: &Config,
    workers: &Workers,
    job: crate::types::JobId,
    to: Option<&str>,
    why: &str,
    by: &str,
) -> Result<crate::cli::Output, crate::cli::CliError> {
    retool_staged(store, config, workers, job, to, why, by, &|_| {})
}

/// [`retool`], telling `stage` where it is.
///
/// The move is written down before the worker is asked to make it, and
/// cleared when `tools.changed` is recorded. A `yardd` killed, or a
/// connection dropped, between the link's move and its record leaves the
/// written move behind; [`settle_moves`] reads the link and records what it
/// finds, so no job runs a version its record does not name for longer than
/// that.
#[allow(clippy::too_many_arguments)]
pub(crate) fn retool_staged(
    store: &Store,
    config: &Config,
    workers: &Workers,
    job: crate::types::JobId,
    to: Option<&str>,
    why: &str,
    by: &str,
    stage: &dyn Fn(Stage),
) -> Result<crate::cli::Output, crate::cli::CliError> {
    use crate::cli::CliError;
    // One move at a time, from the read of the job's record to its commit:
    // two overlapping would move the link in one order and record in the
    // other, so the record and the events would not say where the link is.
    let _moving = match MOVING.try_lock() {
        Ok(held) => held,
        Err(std::sync::TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => {
            stage(Stage::Blocked);
            MOVING.lock().unwrap_or_else(PoisonError::into_inner)
        }
    };
    stage(Stage::Holding);
    let (job, ticket, host) = store
        .job_placed(job)?
        .ok_or_else(|| CliError::Service(format!("no job {}", job.0)))?;
    if job.state.is_some() {
        return Err(CliError::Service(format!("job {} has ended", job.id.0)));
    }
    if store.job_tools(job.id)?.is_none() {
        return Err(CliError::Service(format!(
            "job {} runs no tools version, so it cannot move",
            job.id.0
        )));
    }
    let connection = workers
        .get(&host)
        .ok_or_else(|| CliError::Service(format!("{host}'s worker is not connected")))?;
    // An earlier move of this job that died before its record is recorded
    // first, so this one starts from where the link is.
    settle_job(store, config, &connection, &job, ticket)?;
    let Some((recorded, unpinned)) = store.job_tools(job.id)? else {
        return Err(CliError::Service(format!(
            "job {} runs no tools version, so it cannot move",
            job.id.0
        )));
    };
    store.begin_job_move(
        job.id,
        &ToolsMove {
            to: to.map(str::to_string),
            by: by.to_string(),
            why: why.to_string(),
        },
    )?;
    let reply = connection.call(|id| Message::Retool {
        id,
        key: job.key.clone(),
        to: to.map(str::to_string),
    });
    let reply = match reply {
        Ok(reply) => reply,
        // The worker refused, or its runner's connection broke after the
        // call reached it: the link most likely did not move, but a runner
        // that moved it and lost its answer leaves it moved. The link is
        // read, under the ticket's lock on the host, and the written move
        // settled against it; when it cannot be read, the move stays written
        // for `settle_moves`.
        Err(error @ crate::ports::PortError::Failed { .. }) => {
            let settled = settle_job(store, config, &connection, &job, ticket)
                .err()
                .map_or(String::new(), |unread| format!("; {unread}"));
            return Err(CliError::Service(format!(
                "retool job {}: {error}{settled}",
                job.id.0
            )));
        }
        // No answer: the link may have moved. The written move stays, for
        // `settle_moves` to read the link against.
        Err(error) => {
            return Err(CliError::Service(format!(
                "retool job {}: {error}",
                job.id.0
            )));
        }
    };
    let Message::Reply { ok, .. } = reply else {
        return Err(CliError::Service(format!(
            "unexpected reply to retool: {reply:?}"
        )));
    };
    let Some(to) = ok["to"].as_str() else {
        return Err(CliError::Service(format!(
            "unexpected reply to retool: {ok}"
        )));
    };
    // The change is recorded from the version `yardd` has on the job, not
    // the one the worker says it moved from: a retool that moved the link and
    // died before this record is run again, finds the link already there,
    // and still records the move from where the record had the job.
    if recorded == to {
        store.end_job_move(job.id)?;
        return Ok(output(
            serde_json::json!({"job": job.id.0, "from": recorded, "to": to, "by": by, "why": why}),
            format!("job {} is on tools {to} already", job.id.0),
        ));
    }
    let payload = record_move(
        store, config, job.id, ticket, &recorded, to, &unpinned, by, why,
    )?;
    Ok(output(
        payload,
        format!("job {} moved from tools {recorded} to {to}", job.id.0),
    ))
}

/// Append `tools.changed` for `job`'s move from `from` to `to`, record the
/// version, clear the written move and report to the chief of staff, in one
/// transaction.
#[allow(clippy::too_many_arguments)]
fn record_move(
    store: &Store,
    config: &Config,
    job: crate::types::JobId,
    ticket: crate::types::TicketId,
    from: &str,
    to: &str,
    unpinned: &[String],
    by: &str,
    why: &str,
) -> Result<serde_json::Value, StoreError> {
    let payload = serde_json::json!({
        "job": job.0, "from": from, "to": to, "by": by, "why": why,
    });
    // The report's headline is one line of at most 70 characters whatever the
    // explanation holds: a post the store refuses would undo the move's
    // record after the link moved.
    let headline = fit_template(&format!("{by} moved job {} to tools {to}", job.0));
    store.atomically(|| {
        // The event `tools.changed` {`job`, `from`, `to`, `by`, `why`}: `yard job retool` moved
        // the running job `job` from tools version `from` to `to` on its host
        // (`docs/design/worker.md`, section 9). Appended by yardd after the worker moved the
        // job's link, with the job's recorded version and, when `by` is not the chief of
        // staff, a `report` to the chief of staff, in one transaction. The conductor skips it.
        store.append_event(ticket, "tools.changed", &payload)?;
        store.set_job_tools(job, to, unpinned)?;
        store.end_job_move(job)?;
        if let Some(chief) = config.chief().filter(|chief| *chief != by) {
            store.new_post_headed(
                &NewPost {
                    sender: by.to_string(),
                    addressee: Some(chief.to_string()),
                    kind: PostKind::Post,
                    ticket: Some(ticket),
                    reply_to: None,
                    body: format!("{by} moved job {} from tools {from} to {to}: {why}", job.0),
                },
                &[],
                &headline,
            )?;
        }
        Ok::<_, StoreError>(())
    })?;
    Ok(payload)
}

/// Settle the written move of `job`, if any, against the link on its host:
/// the version the worker reports is recorded as the move's result when it
/// is not the recorded one, and the written move is cleared either way. A
/// link read unmoved stays unmoved: the runner reads it under the ticket's
/// lock, and a `retool` queued on that lock from a connection that dropped
/// refuses once it gets it. The caller holds [`MOVING`].
fn settle_job(
    store: &Store,
    config: &Config,
    connection: &crate::ports::job_runner::remote::Connection,
    job: &crate::store::Job,
    ticket: crate::types::TicketId,
) -> Result<(), crate::cli::CliError> {
    use crate::cli::CliError;
    let Some(moving) = store.job_move(job.id)? else {
        return Ok(());
    };
    let Some((recorded, unpinned)) = store.job_tools(job.id)? else {
        return Ok(store.end_job_move(job.id)?);
    };
    let reply = connection
        .call(|id| Message::ToolsOf {
            id,
            key: job.key.clone(),
        })
        .map_err(|error| CliError::Service(format!("reading job {}'s tools: {error}", job.id.0)))?;
    let Message::Reply { ok, .. } = reply else {
        return Err(CliError::Service(format!(
            "unexpected reply to tools_of: {reply:?}"
        )));
    };
    match ok["version"].as_str() {
        Some(actual) if actual != recorded => {
            record_move(
                store,
                config,
                job.id,
                ticket,
                &recorded,
                actual,
                &unpinned,
                &moving.by,
                &format!("{} (recorded after the move was interrupted)", moving.why),
            )?;
        }
        _ => store.end_job_move(job.id)?,
    }
    Ok(())
}

/// Settle every written move whose worker is connected. The deployer's pass
/// runs it, so a `yardd` that died between a link's move and its record
/// records the move at its next start.
pub(crate) fn settle_moves(
    store: &Store,
    config: &Config,
    workers: &Workers,
) -> Result<(), crate::cli::CliError> {
    let moving = store.moving_jobs()?;
    if moving.is_empty() {
        return Ok(());
    }
    let _moving = MOVING.lock().unwrap_or_else(PoisonError::into_inner);
    for id in moving {
        let Some((job, ticket, host)) = store.job_placed(id)? else {
            continue;
        };
        let Some(connection) = workers.get(&host) else {
            continue;
        };
        settle_job(store, config, &connection, &job, ticket)?;
    }
    Ok(())
}

/// Held by [`retool`] from its read of a job's record to its commit.
static MOVING: Mutex<()> = Mutex::new(());

/// `yard job show`: a job's record and the tools version it runs with.
pub(crate) fn show(
    store: &Store,
    job: crate::types::JobId,
) -> Result<crate::cli::Output, crate::cli::CliError> {
    use crate::cli::CliError;
    // A `--slot` helper has a host but no run or ticket.
    if let Some(placed) = store.slot_helper(job)? {
        let state = store.helper(job)?.state;
        let word = state.map_or("running".to_string(), |s| format!("{s:?}").to_lowercase());
        return Ok(output(
            serde_json::json!({
                "job": job.0,
                "host": placed.host,
                "kind": crate::ports::job_runner::JobKind::Helper,
                "state": state,
            }),
            format!("job {} (Helper) on {}: {word}", job.0, placed.host),
        ));
    }
    let (job, ticket, host) = store
        .job_placed(job)?
        .ok_or_else(|| CliError::Service(format!("no job {}", job.0)))?;
    let tools = store.job_tools(job.id)?;
    let state = match job.state {
        Some(state) => format!("{state:?}").to_lowercase(),
        None => "running".to_string(),
    };
    let mut text = format!(
        "job {} ({:?}) of {ticket} on {host}: {state}\ntools: {}",
        job.id.0,
        job.kind,
        tools
            .as_ref()
            .map_or("unpinned", |(version, _)| version.as_str()),
    );
    if let Some((_, unpinned)) = &tools
        && !unpinned.is_empty()
    {
        text.push_str(&format!("\nskills not pinned for: {}", unpinned.join(", ")));
    }
    if let Some(moving) = store.job_move(job.id)? {
        text.push_str(&format!(
            "\na retool to {} by {} is not recorded yet; yardd records it when the host answers",
            moving.to.as_deref().unwrap_or("current"),
            moving.by
        ));
    }
    Ok(output(
        serde_json::json!({
            "job": job.id.0,
            "ticket": ticket.0,
            "host": host,
            "kind": job.kind,
            "state": job.state,
            "tools": tools.as_ref().map(|(version, _)| version),
            "unpinned_skills": tools.map(|(_, unpinned)| unpinned).unwrap_or_default(),
        }),
        text,
    ))
}

fn output(value: serde_json::Value, text: String) -> crate::cli::Output {
    crate::cli::Output {
        value,
        text,
        code: 0,
        raw: false,
        notes: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader};
    use std::net::{TcpListener, TcpStream};
    use std::sync::Mutex;

    use super::*;
    use crate::ports::job_runner::remote::Connection;
    use crate::store::{NewTicket, testing};
    use crate::types::Timestamp;
    use crate::worker::protocol::ToolsAt;

    const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

    /// The example config with `[tools]` set and every host's jobs in a
    /// worker.
    fn config() -> Config {
        let text = crate::config::testing::full("yard.db");
        let mut config = Config::parse(&text, std::path::Path::new("")).unwrap();
        config.tools = Some(crate::config::Tools {
            repo: "example/widgets".to_string(),
            notify: Some(vec!["switchyard".to_string()]),
            forbid: vec!["secret".to_string()],
        });
        for host in config.hosts.values_mut() {
            host.worker_token = Some("token".into());
        }
        config
    }

    /// A connection for `host` as yardd holds it, and the worker's end.
    fn connect(workers: &Workers, host: &str) -> (Arc<Connection>, BufReader<TcpStream>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let worker = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (yardd, _) = listener.accept().unwrap();
        let connection = Arc::new(Connection::new(host, yardd));
        assert!(workers.insert(connection.clone()));
        (connection, BufReader::new(worker))
    }

    fn read(worker: &mut BufReader<TcpStream>) -> Message {
        let mut line = String::new();
        worker.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    }

    /// A store whose tools repo merged `SHA` through a ticket whose body says
    /// what running work should do.
    fn merged() -> Store {
        let store = testing::store()
            .0
            .with_tools_repo(Some("example/widgets".to_string()));
        let ticket = store
            .new_ticket(&NewTicket {
                body: "## Problem\nx\n\n## Done when\ny".to_string(),
                ..testing::new_ticket("tools: faster delegate", &[])
            })
            .unwrap();
        store
            .append_event(
                ticket.id,
                "merge.done",
                &serde_json::json!({"pr": 7, "commit": SHA}),
            )
            .unwrap();
        store
    }

    /// What GitHub says of the merged PR: its title, and a body with the
    /// section the ticket's own text lacks.
    fn github() -> PrText {
        Box::new(|repo, pr, sha| {
            assert_eq!(repo, "example/widgets");
            assert_eq!((pr, sha), (Some(7), SHA));
            Some((
                "PR: faster delegate".to_string(),
                "Why.\n\n## For running work\nRestart your lane.\n\n## Notes\nz".to_string(),
            ))
        })
    }

    fn host(config: &Config) -> String {
        config.hosts.keys().next().unwrap().clone()
    }

    #[test]
    fn a_restarted_yardd_sends_the_merged_version_and_a_behind_worker_gets_it() {
        let (config, store) = (config(), merged());
        let workers = Arc::new(Workers::default());
        let (connection, mut worker) = connect(&workers, &host(&config));
        // The worker registered holding deploy 0's version: behind.
        connection.set_tools(
            true,
            Some(ToolsAt {
                version: "aaaaaaaaaaaa-11111111".to_string(),
                n: 0,
            }),
        );
        // A fresh deployer is what a yardd killed after `merge.done` starts.
        let mut deployer = Deployer::new(config.clone(), workers.clone());
        deployer.pass(&store, Instant::now()).unwrap();
        match read(&mut worker) {
            Message::Tools {
                sha,
                n,
                repo,
                forbid,
            } => {
                assert_eq!(
                    (sha.as_str(), n, repo.as_str()),
                    (SHA, 1, "example/widgets")
                );
                assert_eq!(forbid, vec!["secret".to_string()]);
            }
            other => panic!("{other:?}"),
        }
        // Sent once: a second pass waits for the answer.
        deployer.pass(&store, Instant::now()).unwrap();
        assert_eq!(connection.tools().sent, Some(1));
        // An unpinned worker is sent nothing.
        let workers = Arc::new(Workers::default());
        let (connection, _worker) = connect(&workers, &host(&config));
        connection.set_tools(false, None);
        Deployer::new(config, workers)
            .pass(&store, Instant::now())
            .unwrap();
        assert_eq!(connection.tools().sent, None);
    }

    #[test]
    fn the_note_names_the_pr_its_running_work_text_old_jobs_and_a_silent_host() {
        let (config, store) = (config(), merged());
        let ticket = store.new_ticket(&testing::new_ticket("lane", &[])).unwrap();
        let run = store.start_run(ticket.id, "lane-host").unwrap();
        let job = store
            .new_job(run, ticket.id, crate::ports::job_runner::JobKind::Build)
            .unwrap();
        store
            .set_job_tools(job.id, "aaaaaaaaaaaa-11111111", &[])
            .unwrap();
        let workers = Arc::new(Workers::default());
        let (connection, mut worker) = connect(&workers, &host(&config));
        connection.set_tools(true, None);
        let mut deployer = Deployer::new(config.clone(), workers).with_pr_text(github());
        let start = Instant::now();
        deployer.pass(&store, start).unwrap();
        assert!(matches!(read(&mut worker), Message::Tools { .. }));
        let since = Timestamp(0);
        // Not every host answered and five minutes have not passed: no note.
        if config.hosts.len() > 1 {
            deployer.pass(&store, start).unwrap();
            assert!(store.posts_since(since).unwrap().is_empty());
        }
        connection.receive(Message::ToolsOk {
            n: 1,
            version: SHA[..12].to_string(),
        });
        deployer.pass(&store, start + NOTE_AFTER).unwrap();
        let posts = store.posts_since(since).unwrap();
        assert_eq!(posts.len(), 1, "{posts:?}");
        let note = &posts[0];
        assert_eq!(
            (note.kind, note.addressee.as_str()),
            (PostKind::Post, "switchyard")
        );
        let body = &note.body;
        assert!(body.contains("PR: faster delegate (#7)"), "{body}");
        assert!(!body.contains("tools: faster delegate"), "{body}");
        assert!(body.contains("Restart your lane."), "{body}");
        assert!(
            body.contains(&format!("job {} on ticket {}", job.id.0, ticket.id.0)),
            "{body}"
        );
        assert!(body.contains("aaaaaaaaaaaa-11111111"), "{body}");
        assert!(!body.contains("delegate:"), "{body}");
        let silent: Vec<_> = config.hosts.keys().skip(1).cloned().collect();
        match silent.is_empty() {
            true => assert!(body.contains("Every host answered."), "{body}"),
            false => assert!(body.contains(&silent.join(", ")), "{body}"),
        }
        assert!(store.tools_noted(1).unwrap());
        // Posted once.
        deployer.pass(&store, start + NOTE_AFTER).unwrap();
        assert_eq!(store.posts_since(since).unwrap().len(), 1);
    }

    /// A version of the same commit named with a `delegate` hash, from
    /// before `delegate` left yard, is not the version named by the commit
    /// alone: the jobs still on it are on an older version.
    #[test]
    fn a_job_on_a_delegate_named_version_of_the_same_commit_is_on_an_older_version() {
        let (config, store) = (config(), merged());
        let ticket = store.new_ticket(&testing::new_ticket("lane", &[])).unwrap();
        let run = store.start_run(ticket.id, &host(&config)).unwrap();
        let job = store
            .new_job(run, ticket.id, crate::ports::job_runner::JobKind::Build)
            .unwrap();
        let old = format!("{}-11111111", &SHA[..12]);
        store.set_job_tools(job.id, &old, &[]).unwrap();
        let workers = Arc::new(Workers::default());
        let (connection, mut worker) = connect(&workers, &host(&config));
        connection.set_tools(true, None);
        let mut deployer = Deployer::new(config.clone(), workers).with_pr_text(github());
        let start = Instant::now();
        deployer.pass(&store, start).unwrap();
        assert!(matches!(read(&mut worker), Message::Tools { .. }));
        connection.receive(Message::ToolsOk {
            n: 1,
            version: SHA[..12].to_string(),
        });
        deployer.pass(&store, start + NOTE_AFTER).unwrap();
        let body = &store.posts_since(Timestamp(0)).unwrap()[0].body;
        assert!(
            body.contains(&format!("job {} on ticket", job.id.0)),
            "{body}"
        );
        assert!(body.contains(&old), "{body}");
        assert!(
            !body.contains("No running job is on an older version"),
            "{body}"
        );
    }

    /// A deploy asked for while the one before it waits for answers is
    /// settled, with its record and its note, when the newer one takes over.
    #[test]
    fn a_deploy_replaced_before_it_finished_still_gets_its_record_and_note() {
        let (config, store) = (config(), merged());
        let workers = Arc::new(Workers::default());
        let mut deployer = Deployer::new(config.clone(), workers.clone()).with_pr_text(github());
        let start = Instant::now();
        deployer.pass(&store, start).unwrap();
        assert!(!store.tools_noted(1).unwrap());
        let second = "b".repeat(40);
        let n = store
            .want_tools("example/widgets", &second, None, None, "surveyor")
            .unwrap();
        assert_eq!(n, 2);
        deployer.pass(&store, start).unwrap();
        assert!(store.tools_noted(1).unwrap(), "deploy 1 has its record");
        assert!(!store.tools_noted(2).unwrap());
        let posts = store.posts_since(Timestamp(0)).unwrap();
        assert_eq!(posts.len(), 1, "{posts:?}");
        assert!(
            posts[0].body.contains("Tools deploy 1 at"),
            "{}",
            posts[0].body
        );
        assert!(
            posts[0].body.contains("deploy 2 replaced it"),
            "{}",
            posts[0].body
        );
        // A `yardd` that started after the replacement settles it too.
        let store = merged();
        store
            .want_tools("example/widgets", &second, None, None, "surveyor")
            .unwrap();
        Deployer::new(config, workers).pass(&store, start).unwrap();
        assert!(store.tools_noted(1).unwrap());
    }

    /// A deploy by hand has no ticket: its note quotes the merged PR GitHub
    /// lists for the commit, or says it could not read one.
    #[test]
    fn a_deploy_by_hand_quotes_the_pr_github_lists_for_its_commit() {
        let (config, store) = (config(), testing::store().0);
        store
            .want_tools("example/widgets", SHA, None, None, "surveyor")
            .unwrap();
        let asked = std::sync::Arc::new(Mutex::new(Vec::new()));
        let seen = asked.clone();
        let reads: PrText = Box::new(move |repo, pr, sha| {
            seen.lock()
                .unwrap()
                .push((repo.to_string(), pr, sha.to_string()));
            Some((
                "Faster delegate".to_string(),
                "## For running work\nRe-run your gate.".to_string(),
            ))
        });
        let workers = Arc::new(Workers::default());
        let mut deployer = Deployer::new(config.clone(), workers.clone()).with_pr_text(reads);
        let start = Instant::now();
        deployer.pass(&store, start).unwrap();
        deployer.pass(&store, start + NOTE_AFTER).unwrap();
        let body = &store.posts_since(Timestamp(0)).unwrap()[0].body;
        assert!(body.contains("Faster delegate"), "{body}");
        assert!(body.contains("Re-run your gate."), "{body}");
        assert!(!body.contains("deployed by"), "{body}");
        assert_eq!(
            *asked.lock().unwrap(),
            [("example/widgets".to_string(), None, SHA.to_string())]
        );
        // With no PR to read, it says so rather than that there is no section.
        let store = testing::store().0;
        store
            .want_tools("example/widgets", SHA, None, None, "surveyor")
            .unwrap();
        let mut deployer = Deployer::new(config, workers);
        deployer.pass(&store, start).unwrap();
        deployer.pass(&store, start + NOTE_AFTER).unwrap();
        let body = &store.posts_since(Timestamp(0)).unwrap()[0].body;
        assert!(body.contains("deployed by surveyor"), "{body}");
        assert!(body.contains("could not be read"), "{body}");
        assert!(!body.contains("no `## For running work` section"), "{body}");
    }

    #[test]
    fn a_host_that_does_not_answer_is_named_after_five_minutes() {
        let (config, store) = (config(), merged());
        let workers = Arc::new(Workers::default());
        let mut deployer = Deployer::new(config.clone(), workers);
        let start = Instant::now();
        deployer.pass(&store, start).unwrap();
        assert!(store.posts_since(Timestamp(0)).unwrap().is_empty());
        deployer.pass(&store, start + NOTE_AFTER).unwrap();
        let body = &store.posts_since(Timestamp(0)).unwrap()[0].body;
        assert!(
            body.contains(&format!("Not answered after 5 min: {}", host(&config))),
            "{body}"
        );
        assert!(
            body.contains("No running job is on an older version."),
            "{body}"
        );
    }

    /// A job on a version of the same commit named with a `delegate` hash,
    /// on a host that has not answered, is on an older version.
    #[test]
    fn a_silent_hosts_job_on_a_delegate_named_version_of_the_same_commit_is_listed() {
        let (config, store) = (config(), merged());
        let ticket = store.new_ticket(&testing::new_ticket("lane", &[])).unwrap();
        let run = store.start_run(ticket.id, "silent-host").unwrap();
        let job = store
            .new_job(run, ticket.id, crate::ports::job_runner::JobKind::Build)
            .unwrap();
        let old = format!("{}-11111111", &SHA[..12]);
        store.set_job_tools(job.id, &old, &[]).unwrap();
        let workers = Arc::new(Workers::default());
        let (connection, mut worker) = connect(&workers, &host(&config));
        connection.set_tools(true, None);
        let mut deployer = Deployer::new(config.clone(), workers).with_pr_text(github());
        let start = Instant::now();
        deployer.pass(&store, start).unwrap();
        assert!(matches!(read(&mut worker), Message::Tools { .. }));
        connection.receive(Message::ToolsOk {
            n: 1,
            version: SHA[..12].to_string(),
        });
        deployer.pass(&store, start + NOTE_AFTER).unwrap();
        let body = &store.posts_since(Timestamp(0)).unwrap()[0].body;
        assert!(
            body.contains(&format!("job {} on ticket", job.id.0)),
            "{body}"
        );
        assert!(body.contains("(silent-host)"), "{body}");
        assert!(
            !body.contains("No running job is on an older version"),
            "{body}"
        );
    }

    /// A running job and the worker that moves it: `retool` asks the worker,
    /// which answers `{from, to}` as `reply` says.
    fn retool_world() -> (
        Config,
        Store,
        Arc<Workers>,
        crate::store::Job,
        crate::types::TicketId,
        BufReader<TcpStream>,
        Arc<Connection>,
    ) {
        let mut config = config();
        config.roles = Some(std::collections::BTreeMap::new());
        for role in ["chief", "surveyor"] {
            let table = crate::config::Role {
                chief: role == "chief",
                ..Default::default()
            };
            config
                .roles
                .as_mut()
                .unwrap()
                .insert(role.to_string(), table);
        }
        let store = testing::store().0;
        let ticket = store.new_ticket(&testing::new_ticket("lane", &[])).unwrap();
        let run = store.start_run(ticket.id, &host(&config)).unwrap();
        let job = store
            .new_job(run, ticket.id, crate::ports::job_runner::JobKind::Build)
            .unwrap();
        store
            .set_job_tools(job.id, "aaaaaaaaaaaa-11111111", &[])
            .unwrap();
        let workers = Arc::new(Workers::default());
        let (connection, worker) = connect(&workers, &host(&config));
        (config, store, workers, job, ticket.id, worker, connection)
    }

    /// Answer the worker's next line as a worker that moved the job to
    /// `to` from `from`.
    fn answer_retool(
        mut worker: BufReader<TcpStream>,
        connection: Arc<Connection>,
        from: &str,
        to: &str,
    ) -> std::thread::JoinHandle<()> {
        let ok = serde_json::json!({"from": from, "to": to});
        std::thread::spawn(move || {
            let Message::Retool { id, .. } = read(&mut worker) else {
                panic!("not a retool");
            };
            connection.receive(Message::Reply { id, ok });
        })
    }

    /// An explanation of any length, on several lines, is the report's body:
    /// the report's headline is one fitted line, so the store takes it and the
    /// move is recorded.
    #[test]
    fn retool_with_a_long_explanation_records_the_move_and_posts_the_report() {
        let (config, store, workers, job, ticket, worker, connection) = retool_world();
        let to = "bbbbbbbbbbbb-22222222";
        let answering = answer_retool(worker, connection, "aaaaaaaaaaaa-11111111", to);
        let why = format!(
            "the gate changed\n{}",
            "and the lane waits on it. ".repeat(20)
        );
        assert!(why.len() > 140);
        retool(&store, &config, &workers, job.id, None, &why, "surveyor").unwrap();
        answering.join().unwrap();
        assert_eq!(store.job_tools(job.id).unwrap().unwrap().0, to);
        let events = store.events(ticket).unwrap();
        assert!(events.iter().any(|event| event.name == "tools.changed"));
        let posts = store.posts_since(Timestamp(0)).unwrap();
        let report = posts
            .iter()
            .find(|post| post.kind == PostKind::Post)
            .expect("the report to the chief of staff");
        assert_eq!(report.addressee, "chief");
        assert!(report.body.contains(why.trim_end()), "{}", report.body);
        assert!(report.headline().len() <= 140);
    }

    /// A retool whose first try moved the link and died before the record
    /// is run again: the link is on the version already, and the move is
    /// still recorded from the version the record had.
    #[test]
    fn a_retool_run_again_after_the_link_moved_records_the_move_from_the_record() {
        let (config, store, workers, job, ticket, worker, connection) = retool_world();
        let to = "bbbbbbbbbbbb-22222222";
        // The worker says the link was `to` already.
        let answering = answer_retool(worker, connection, to, to);
        retool(&store, &config, &workers, job.id, None, "again", "surveyor").unwrap();
        answering.join().unwrap();
        let changed: Vec<_> = store
            .events(ticket)
            .unwrap()
            .into_iter()
            .filter(|event| event.name == "tools.changed")
            .collect();
        assert_eq!(changed.len(), 1);
        let payload = &changed[0].payload;
        assert_eq!(payload["from"], "aaaaaaaaaaaa-11111111");
        assert_eq!(payload["to"], to);
        assert_eq!(store.job_tools(job.id).unwrap().unwrap().0, to);
    }

    /// The connection drops after the worker was asked and before its answer:
    /// the link may have moved. The move was written down before the worker
    /// was asked, so when the host's worker is back `yardd` reads the link,
    /// records `tools.changed` from the recorded version, and clears it.
    #[test]
    fn a_retool_interrupted_after_the_link_moved_is_recorded_when_the_host_answers() {
        let (config, store, workers, job, ticket, mut worker, connection) = retool_world();
        let (old, to) = ("aaaaaaaaaaaa-11111111", "bbbbbbbbbbbb-22222222");
        let dropping = std::thread::spawn({
            let connection = connection.clone();
            move || {
                assert!(matches!(read(&mut worker), Message::Retool { .. }));
                // The worker moved the link; the connection fails before it
                // answers.
                connection.close();
            }
        });
        let error = retool(
            &store,
            &config,
            &workers,
            job.id,
            Some(to),
            "gate",
            "surveyor",
        );
        dropping.join().unwrap();
        assert!(error.is_err());
        // Nothing recorded the move, and the written move is what is left.
        assert_eq!(store.job_tools(job.id).unwrap().unwrap().0, old);
        assert_eq!(
            store.job_move(job.id).unwrap().unwrap().to.as_deref(),
            Some(to)
        );
        assert!(
            !store
                .events(ticket)
                .unwrap()
                .iter()
                .any(|event| event.name == "tools.changed")
        );
        // A yardd that was killed has the same store: the worker is not
        // there, so nothing settles; its pass leaves the move written.
        settle_moves(&store, &config, &Workers::default()).unwrap();
        assert!(store.job_move(job.id).unwrap().is_some());
        // The worker is back, with its link on `to`.
        let (back, mut worker) = connect(&workers, &host(&config));
        let answering = std::thread::spawn(move || {
            let Message::ToolsOf { id, .. } = read(&mut worker) else {
                panic!("not a tools_of");
            };
            back.receive(Message::Reply {
                id,
                ok: serde_json::json!({"version": to, "unpinned": []}),
            });
        });
        settle_moves(&store, &config, &workers).unwrap();
        answering.join().unwrap();
        let changed: Vec<_> = store
            .events(ticket)
            .unwrap()
            .into_iter()
            .filter(|event| event.name == "tools.changed")
            .collect();
        assert_eq!(changed.len(), 1);
        assert_eq!(changed[0].payload["from"], old);
        assert_eq!(changed[0].payload["to"], to);
        assert_eq!(changed[0].payload["by"], "surveyor");
        assert_eq!(store.job_tools(job.id).unwrap().unwrap().0, to);
        assert_eq!(store.job_move(job.id).unwrap(), None);
        // Settled once: another pass records nothing more.
        settle_moves(&store, &config, &workers).unwrap();
    }

    /// Answer a refused retool as a worker does, then the read of the link
    /// that follows it with `version`.
    fn refuse_retool(
        mut worker: BufReader<TcpStream>,
        connection: Arc<Connection>,
        message: &str,
        version: &str,
    ) -> std::thread::JoinHandle<()> {
        let (message, version) = (message.to_string(), version.to_string());
        std::thread::spawn(move || {
            let Message::Retool { id, .. } = read(&mut worker) else {
                panic!("not a retool");
            };
            connection.receive(Message::Error {
                id,
                error: crate::worker::protocol::CallError::from_port(
                    &crate::ports::PortError::Failed {
                        port: "job_runner",
                        message,
                    },
                ),
            });
            let Message::ToolsOf { id, .. } = read(&mut worker) else {
                panic!("not a tools_of");
            };
            connection.receive(Message::Reply {
                id,
                ok: serde_json::json!({"version": version, "unpinned": []}),
            });
        })
    }

    /// A worker that refuses the move clears what was written once it reads
    /// the link unmoved: no move is left to settle.
    #[test]
    fn a_worker_that_refuses_a_retool_leaves_no_written_move() {
        let (config, store, workers, job, ticket, worker, connection) = retool_world();
        let refusing = refuse_retool(
            worker,
            connection,
            "tools version bbbbbbbbbbbb is not installed",
            "aaaaaaaaaaaa-11111111",
        );
        let error = retool(
            &store,
            &config,
            &workers,
            job.id,
            Some("bbbbbbbbbbbb-22222222"),
            "gate",
            "surveyor",
        )
        .unwrap_err();
        refusing.join().unwrap();
        assert!(error.to_string().contains("not installed"), "{error}");
        assert_eq!(store.job_move(job.id).unwrap(), None);
        assert_eq!(
            store.job_tools(job.id).unwrap().unwrap().0,
            "aaaaaaaaaaaa-11111111"
        );
        assert!(
            !store
                .events(ticket)
                .unwrap()
                .iter()
                .any(|event| event.name == "tools.changed")
        );
    }

    /// A failure the worker answers after the runner moved the link, such as
    /// the runner's connection breaking before its answer, is not taken as a
    /// refusal: the link is read, and the move it shows is recorded.
    #[test]
    fn a_retool_that_fails_after_the_link_moved_records_the_move() {
        let (config, store, workers, job, ticket, worker, connection) = retool_world();
        let (old, to) = ("aaaaaaaaaaaa-11111111", "bbbbbbbbbbbb-22222222");
        let failing = refuse_retool(worker, connection, "the runner's connection closed", to);
        let error = retool(
            &store,
            &config,
            &workers,
            job.id,
            Some(to),
            "gate",
            "surveyor",
        )
        .unwrap_err();
        failing.join().unwrap();
        assert!(error.to_string().contains("connection closed"), "{error}");
        assert_eq!(store.job_tools(job.id).unwrap().unwrap().0, to);
        assert_eq!(store.job_move(job.id).unwrap(), None);
        let changed: Vec<_> = store
            .events(ticket)
            .unwrap()
            .into_iter()
            .filter(|event| event.name == "tools.changed")
            .collect();
        assert_eq!(changed.len(), 1);
        assert_eq!(changed[0].payload["from"], old);
        assert_eq!(changed[0].payload["to"], to);
    }

    /// Two retools of one job run one after the other: the second reads the
    /// record the first wrote, so the events chain and the record names the
    /// version the link is on. Each runs on a connection to the store of its
    /// own, as each request of `yardd` does.
    #[test]
    fn two_retools_of_one_job_do_not_overlap() {
        use crate::ports::clock::fake::FakeClock;
        let mut config = config();
        config.roles = Some(std::collections::BTreeMap::new());
        let path = crate::testing::temp_path("retool.db");
        let _ = std::fs::remove_file(&path);
        for suffix in ["", "-wal", "-shm"] {
            crate::testing::remove_at_exit(std::path::Path::new(&format!(
                "{}{suffix}",
                path.display()
            )));
        }
        let clock = Arc::new(FakeClock::new(Timestamp(1_000)));
        let open = || Store::open(&path, clock.clone()).unwrap();
        let store = open();
        let ticket = store.new_ticket(&testing::new_ticket("lane", &[])).unwrap();
        let run = store.start_run(ticket.id, &host(&config)).unwrap();
        let job = store
            .new_job(run, ticket.id, crate::ports::job_runner::JobKind::Build)
            .unwrap();
        store
            .set_job_tools(job.id, "aaaaaaaaaaaa-11111111", &[])
            .unwrap();
        let workers = Arc::new(Workers::default());
        let (connection, mut worker) = connect(&workers, &host(&config));
        let (v2, v3) = ("bbbbbbbbbbbb-22222222", "cccccccccccc-33333333");
        let mut asked = Vec::new();
        let answer = |worker: &mut BufReader<TcpStream>| {
            let Message::Retool { id, to, .. } = read(worker) else {
                panic!("not a retool");
            };
            let ok = serde_json::json!({"from": "?", "to": to});
            connection.receive(Message::Reply { id, ok });
            to
        };
        let (stage_tx, stage_rx) = std::sync::mpsc::channel();
        std::thread::scope(|scope| {
            let (config, workers, job) = (&config, &workers, job.id);
            let store_one = open();
            scope.spawn(move || {
                retool(
                    &store_one,
                    config,
                    workers,
                    job,
                    Some(v2),
                    "why",
                    "surveyor",
                )
                .unwrap();
            });
            // The first is with the worker, holding the one move at a time.
            let first = read(&mut worker);
            let store_two = open();
            scope.spawn(move || {
                retool_staged(
                    &store_two,
                    config,
                    workers,
                    job,
                    Some(v3),
                    "why",
                    "surveyor",
                    &|stage| {
                        let _ = stage_tx.send(stage);
                    },
                )
                .unwrap();
            });
            // The second's first step is to find the move held, while the
            // first is still with the worker: what it says it found is the
            // handshake, with no wait on time.
            let found = stage_rx.recv().unwrap();
            if found != Stage::Blocked {
                // Fail rather than hang: both retools' calls end at once.
                connection.close();
                panic!("the second retool held the move while the first was with the worker");
            }
            let Message::Retool { id, to, .. } = first else {
                panic!("not a retool");
            };
            asked.push(to.clone());
            connection.receive(Message::Reply {
                id,
                ok: serde_json::json!({"from": "?", "to": to}),
            });
            // Only now does the second reach the worker. It is answered
            // before the check, so a failure ends the test and not hangs it.
            asked.push(answer(&mut worker));
            assert_eq!(stage_rx.recv().unwrap(), Stage::Holding);
        });
        assert_eq!(asked, [Some(v2.to_string()), Some(v3.to_string())]);
        let changed: Vec<_> = store
            .events(ticket.id)
            .unwrap()
            .into_iter()
            .filter(|event| event.name == "tools.changed")
            .map(|event| {
                let text = |key: &str| event.payload[key].as_str().unwrap().to_string();
                (text("from"), text("to"))
            })
            .collect();
        let first = "aaaaaaaaaaaa-11111111".to_string();
        assert_eq!(
            changed,
            [(first, v2.to_string()), (v2.to_string(), v3.to_string())]
        );
        assert_eq!(store.job_tools(job.id).unwrap().unwrap().0, v3);
        let _ = std::fs::remove_file(&path);
    }

    /// With no host answering, a silent host's job is on an older version
    /// unless its version is this commit's: one named with a `delegate` hash
    /// is listed, one named by the commit alone is not.
    #[test]
    fn a_silent_hosts_job_is_listed_unless_its_version_is_the_commits() {
        for (version, listed) in [
            (format!("{}-11111111", &SHA[..12]), true),
            (SHA[..12].to_string(), false),
            ("aaaaaaaaaaaa".to_string(), true),
        ] {
            let (config, store) = (config(), merged());
            let ticket = store.new_ticket(&testing::new_ticket("lane", &[])).unwrap();
            let run = store.start_run(ticket.id, "silent-host").unwrap();
            let job = store
                .new_job(run, ticket.id, crate::ports::job_runner::JobKind::Build)
                .unwrap();
            store.set_job_tools(job.id, &version, &[]).unwrap();
            let workers = Arc::new(Workers::default());
            let mut deployer = Deployer::new(config, workers).with_pr_text(github());
            let start = Instant::now();
            deployer.pass(&store, start).unwrap();
            deployer.pass(&store, start + NOTE_AFTER).unwrap();
            let body = &store.posts_since(Timestamp(0)).unwrap()[0].body;
            assert_eq!(
                body.contains(&format!("job {} on ticket", job.id.0)),
                listed,
                "{version}: {body}"
            );
        }
    }

    #[test]
    fn tools_failed_is_an_alert() {
        let (config, store) = (config(), merged());
        let workers = Arc::new(Workers::default());
        let (connection, _worker) = connect(&workers, &host(&config));
        connection.set_tools(true, None);
        connection.receive(Message::ToolsFailed {
            n: 1,
            sha: SHA.to_string(),
            reason: "bin/x holds a forbidden string".to_string(),
        });
        Deployer::new(config, workers)
            .pass(&store, Instant::now())
            .unwrap();
        let posts = store.posts_since(Timestamp(0)).unwrap();
        let alert = posts
            .iter()
            .find(|post| post.kind == PostKind::Alert)
            .unwrap();
        let whole = format!(
            "{}\n{}",
            alert.body,
            alert.detail.clone().unwrap_or_default()
        );
        assert!(whole.contains("forbidden string"), "{whole}");
        crate::store::cards::tests::assert_budget("tools failed", &alert.body);
    }

    #[test]
    fn a_deploy_off_the_base_branch_is_refused() {
        struct Base(bool);
        impl super::super::Lanes for Base {
            fn pass(
                &self,
                _: crate::types::TicketId,
                _: &super::super::Shared,
            ) -> Result<crate::conductor::Report, crate::conductor::ConductorError> {
                unreachable!()
            }
            fn main_ci(
                &self,
                _: &str,
            ) -> Result<crate::ports::github::BaseCi, crate::conductor::ConductorError>
            {
                unreachable!()
            }
            fn adopt(
                &self,
                _: crate::types::TicketId,
                _: &str,
                _: &str,
                _: bool,
            ) -> Result<Vec<crate::store::EventRow>, crate::conductor::ConductorError> {
                unreachable!()
            }
            fn commit_on_base(
                &self,
                _: &str,
                _: &str,
            ) -> Result<bool, crate::conductor::ConductorError> {
                Ok(self.0)
            }
        }
        let (config, store) = (config(), testing::store().0);
        let refused = deploy(&store, &config, &Base(false), SHA, "surveyor").unwrap_err();
        assert!(
            refused
                .to_string()
                .contains("not on example/widgets's base branch"),
            "{refused}"
        );
        assert_eq!(store.newest_tools().unwrap(), None);
        // An abbreviation is refused before the base branch is asked.
        let short = deploy(&store, &config, &Base(true), &SHA[..11], "surveyor").unwrap_err();
        assert!(short.to_string().contains("full commit hash"), "{short}");
        assert_eq!(store.newest_tools().unwrap(), None);
        deploy(&store, &config, &Base(true), SHA, "surveyor").unwrap();
        let wanted = store.newest_tools().unwrap().unwrap();
        assert_eq!((wanted.sha.as_str(), wanted.by.as_str()), (SHA, "surveyor"));
    }

    #[test]
    fn the_running_work_section_is_read_up_to_the_next_heading() {
        let body = "## A\nx\n## For running work\nStop.\nThen start.\n## B\ny";
        assert_eq!(
            for_running_work(body).as_deref(),
            Some("Stop.\nThen start.")
        );
        assert_eq!(for_running_work("## A\nx"), None);
    }
}
