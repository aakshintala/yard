//! `yard job log` (`docs/contracts.md`, "A check or build job's log"): the
//! output of a check or build job, read from `yardd`'s job dirs or, for a
//! log that is not whole there, from the worker that ran the job.
//!
//! Holds: who may read a log, where it is read from and the refusals.
//!
//! Edit it for: What `yard job log` prints.

use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::json;

use super::actor::{self, Actor};
use crate::cli::{CliError, Output};
use crate::config::Config;
use crate::ports::PortError;
use crate::ports::github::{FailedTestPattern, failed_tests};
use crate::ports::job_runner::JobKind;
use crate::ports::job_runner::live::job_log;
use crate::ports::job_runner::remote::{Connection, KEEP, Workers};
use crate::store::Store;
use crate::types::JobId;
use crate::worker::job_file;
use crate::worker::protocol::{Fetched, Message};

/// The most bytes one answer carries of a log.
const CHUNK: u64 = 1 << 20;

/// The most a default print is: the smallest output limit a role can set.
const PRINT_BYTES: usize = 4_000;
/// The share of it the failed tests may take.
const FAILED_BYTES: usize = 1_200;

/// Where a log is read from.
enum Source {
    /// A file on `yardd`'s host, and whether it is only the log's end.
    Local(PathBuf, bool),
    /// The job file `name` on the worker that ran the job.
    Worker(Arc<Connection>, String, String, Option<PathBuf>),
}

/// What is read of a job: its log's source and whether it still runs.
struct Found {
    source: Source,
    running: bool,
    host: String,
    repo: String,
}

fn refuse(text: String) -> CliError {
    CliError::Service(text)
}

/// `yard job log <job>`: the end of the log and its failed tests, or, with
/// `offset`, the bytes of the log from there, for `--out`.
pub(crate) fn log(
    config: &Config,
    store: &Store,
    workers: &Workers,
    actor: &Actor,
    job: i64,
    offset: Option<u64>,
) -> Result<Output, CliError> {
    let found = find(config, store, workers, actor, job)?;
    match offset {
        Some(offset) => {
            if let Source::Local(_, true) = found.source {
                return Err(refuse(format!(
                    "host {} is not connected: only the end of job {job}'s log is on yardd's \
                     host, so the whole log cannot be written",
                    found.host
                )));
            }
            let (data, eof) = read(&found, job, offset)?;
            Ok(Output {
                value: json!({
                    "chunk": STANDARD.encode(data),
                    "eof": eof,
                    "running": found.running,
                }),
                text: String::new(),
                code: 0,
                raw: false,
                notes: Vec::new(),
            })
        }
        None => match print(config, &found, job) {
            Ok(output) => Ok(output),
            Err(error) => match &found.source {
                Source::Worker(_, _, _, Some(copy)) => print(
                    config,
                    &Found {
                        source: Source::Local(copy.clone(), true),
                        running: found.running,
                        host: found.host.clone(),
                        repo: found.repo.clone(),
                    },
                    job,
                ),
                _ => Err(error),
            },
        },
    }
}

fn find(
    config: &Config,
    store: &Store,
    workers: &Workers,
    actor: &Actor,
    job: i64,
) -> Result<Found, CliError> {
    let placed = store
        .job_placed(JobId(job))?
        .filter(|(job, ..)| matches!(job.kind, JobKind::Check | JobKind::Build));
    let Some((record, ticket, run_host)) = placed else {
        return Err(refuse(format!(
            "job {job} is not a check or build job: see `yard session show` for a model job \
             and `yard job output` for a helper job"
        )));
    };
    let repo = store.ticket(ticket)?.repo;
    may_read(config, actor, job, &repo)?;
    let host = store.job_host(&record.key)?.unwrap_or(run_host);
    let running = record.state.is_none();
    let dir = config.jobs.state.join(&record.key);
    let cleaned = || refuse(format!("job {job}'s log has been cleaned up"));
    // The log an ended job recorded: a check's may be its rerun's.
    let recorded = record.log.as_deref().filter(|_| !running);
    let source = if !config.remote(&host) {
        let path = recorded
            .and_then(|path| job_log(&config.jobs.state, path).ok())
            .or_else(|| {
                job_file(&config.jobs.state, &record.key, "stdout")
                    .and_then(|path| job_log(&config.jobs.state, &path.to_string_lossy()).ok())
            });
        match path {
            Some(path) => Source::Local(path, false),
            None if running => {
                return Err(refuse(format!(
                    "job {job} is still running and has no output yet"
                )));
            }
            None => return Err(cleaned()),
        }
    } else {
        let copy = recorded.and_then(|log| job_log(&config.jobs.state, log).ok());
        // yardd's copy of an ended job keeps the last `KEEP` bytes, after a
        // line that says so.
        let cut = copy
            .as_ref()
            .is_some_and(|path| fs::metadata(path).is_ok_and(|file| file.len() > KEEP));
        let name = recorded
            .and_then(|log| Path::new(log).strip_prefix(&dir).ok())
            .map_or_else(|| "stdout".to_string(), |name| name.display().to_string());
        match (copy, workers.get(&host)) {
            (Some(copy), _) if !cut => Source::Local(copy, false),
            (copy, Some(worker)) => Source::Worker(worker, record.key.clone(), name, copy),
            (Some(copy), None) => Source::Local(copy, true),
            (None, None) if running => {
                return Err(refuse(format!(
                    "job {job} is still running and host {host} is not connected, so its log \
                     cannot be read yet",
                    host = crate::config::shown_host(&host)
                )));
            }
            (None, None) => {
                return Err(refuse(format!(
                    "host {host} is not connected, so job {job}'s log cannot be read",
                    host = crate::config::shown_host(&host)
                )));
            }
        }
    };
    Ok(Found {
        source,
        running,
        host,
        repo,
    })
}

/// The role that owns the repo, the chief, the owner and admin read a log.
fn may_read(config: &Config, actor: &Actor, job: i64, repo: &str) -> Result<(), CliError> {
    let owning = config.repo_role(repo);
    let allowed = match actor {
        Actor::Owner | Actor::Admin => true,
        Actor::Identity(name) if name == actor::OWNER_IDENTITY => true,
        Actor::Identity(name) => {
            actor::role_of(name).is_some_and(|role| Some(role) == owning || config.role(role).chief)
        }
        Actor::Uid(_) => false,
    };
    if allowed {
        return Ok(());
    }
    let owner = owning.map_or_else(|| "no role".to_string(), |role| format!("role {role}"));
    Err(refuse(format!(
        "job {job} is on {repo}, owned by {owner}: only that role, the chief and the owner \
         read its log"
    )))
}

/// Up to [`CHUNK`] bytes of the log from `offset`, and whether they reach
/// its end.
fn read(found: &Found, job: i64, offset: u64) -> Result<(Vec<u8>, bool), CliError> {
    match &found.source {
        Source::Local(path, _) => {
            let io = |error: std::io::Error| refuse(format!("job {job}'s log: {error}"));
            let mut file = fs::File::open(path).map_err(io)?;
            file.seek(SeekFrom::Start(offset)).map_err(io)?;
            let mut data = Vec::new();
            file.take(CHUNK).read_to_end(&mut data).map_err(io)?;
            let eof = (data.len() as u64) < CHUNK;
            Ok((data, eof))
        }
        Source::Worker(worker, key, name, _) => {
            let host = &found.host;
            let unread = |error: PortError| match error {
                PortError::HostDown { .. } => refuse(format!(
                    "host {host} is not connected, so job {job}'s log cannot be read",
                    host = crate::config::shown_host(host)
                )),
                _ if found.running => refuse(format!(
                    "job {job} is still running on {host} and its log cannot be read yet",
                    host = crate::config::shown_host(host)
                )),
                error => refuse(format!(
                    "job {job}'s log has been cleaned up or cannot be read on {host}: {error}",
                    host = crate::config::shown_host(host)
                )),
            };
            let reply = worker
                .call(|id| Message::Fetch {
                    id,
                    key: key.clone(),
                    file: Some(name.clone()),
                    output: None,
                    offset,
                    max: CHUNK,
                })
                .map_err(unread)?;
            let fetched = match reply {
                Message::Reply { ok, .. } => serde_json::from_value::<Fetched>(ok)?,
                reply => {
                    return Err(refuse(format!("unexpected reply to fetch: {reply:?}")));
                }
            };
            let data = STANDARD
                .decode(&fetched.data)
                .map_err(|error| refuse(format!("a fetch reply: {error}")))?;
            let eof = fetched.eof || data.is_empty();
            Ok((data, eof))
        }
    }
}

/// The end of the log and the tests it names as failed, within
/// [`PRINT_BYTES`].
fn print(config: &Config, found: &Found, job: i64) -> Result<Output, CliError> {
    let patterns = match config
        .repos
        .get(&found.repo)
        .and_then(|repo| repo.failed_test_pattern.as_ref())
    {
        Some(patterns) => Some(patterns.compile().map_err(refuse)?),
        None => None,
    };
    let named = |text: &str| match &patterns {
        Some(patterns) => FailedTestPattern::failed_tests(patterns, text),
        None => failed_tests(text),
    };
    let mut failed: Vec<String> = Vec::new();
    let mut tail: Vec<u8> = Vec::new();
    // The bytes after the last whole line read, kept for the next chunk.
    let mut part: Vec<u8> = Vec::new();
    let mut offset = 0;
    let mut bytes = 0;
    loop {
        let (data, eof) = read(found, job, offset)?;
        offset += data.len() as u64;
        bytes += data.len();
        tail.extend_from_slice(&data);
        tail.drain(..tail.len().saturating_sub(PRINT_BYTES));
        part.extend_from_slice(&data);
        let whole = match part.iter().rposition(|byte| *byte == b'\n') {
            _ if eof || part.len() as u64 > CHUNK => part.len(),
            Some(end) => end + 1,
            None => 0,
        };
        for name in named(&String::from_utf8_lossy(&part[..whole])) {
            if !failed.contains(&name) {
                failed.push(name);
            }
        }
        part.drain(..whole);
        if eof {
            break;
        }
    }
    let mut head = String::new();
    if found.running {
        head.push_str(&format!("job {job} is still running; its output so far:\n"));
    }
    if let Source::Local(_, true) = found.source {
        head.push_str(&format!(
            "only the end of job {job}'s log on host {} was searched\n",
            found.host
        ));
    }
    if !failed.is_empty() {
        head.push_str("failed tests:\n");
        let mut used = 0;
        for (n, name) in failed.iter().enumerate() {
            used += name.len() + 1;
            if used > FAILED_BYTES {
                head.push_str(&format!("and {} more\n", failed.len() - n));
                break;
            }
            head.push_str(name);
            head.push('\n');
        }
    }
    let note = "the end of the log (--out <path> writes all of it):\n";
    let room = PRINT_BYTES.saturating_sub(head.len() + note.len());
    let text = String::from_utf8_lossy(&tail);
    let mut start = text.len().saturating_sub(room);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    if start > 0 || bytes > tail.len() {
        head.push_str(note);
    }
    let text = format!("{head}{}", &text[start..]);
    Ok(Output {
        value: json!({
            "job": job,
            "running": found.running,
            "failed_tests": failed,
            "text": text,
        }),
        text,
        code: 0,
        raw: false,
        notes: Vec::new(),
    })
}
