//! The worker's side of the session log (`docs/design/harness.md`, section
//! 3), and the removal of a job's directory once `yardd` holds its log
//! whole and its ticket is closed (D-350-1, D21; t-620).

use std::time::Instant;

use super::protocol::{self, JobDirState, Message};
use super::{LOG_ANSWER, LOG_BATCH, Link, Worker, failed, key_kind};
use crate::ports::job_runner::JobKind;

/// How many log reads go by between two asks of `yardd` whether a job
/// whose log it holds whole has its ticket closed yet: about a minute at
/// [`super::LOG_EVERY`].
const RECHECK_EVERY: u32 = 30;

/// Where the worker stands with one job's session log.
#[derive(Debug, Default)]
pub(super) struct LogCursor {
    /// The number `yardd` named for the next event; none until it has.
    pub(super) next: Option<u64>,
    /// When the batch waiting on its `log.next` went.
    pub(super) asked: Option<Instant>,
    /// The job has ended and `yardd` has every event of it.
    pub(super) done: bool,
    /// The last `log.next` said the job's ticket is closed in `yardd`'s
    /// store. A parked ticket is open.
    pub(super) closed: bool,
    /// yardd refused ownership; keep the directory and persist the refusal.
    pub(super) refused: bool,
    /// The runner has checked the persistent refusal mark.
    pub(super) refusal_checked: bool,
    pub(super) refusal_saved: bool,
    /// When a whole log last asked `yardd` whether its ticket is closed.
    pub(super) checked: Option<Instant>,
}

impl Worker {
    /// Take `yardd`'s `log.next` for `job`.
    pub(super) fn log_next(&self, job: String, next: u64, closed: bool, refused: bool) {
        let mut logs = self.lock_logs();
        let cursor = logs.entry(job).or_default();
        cursor.next = Some(next);
        cursor.asked = None;
        cursor.closed = closed;
        cursor.refused = refused;
    }

    /// One look at the session logs (`docs/design/harness.md`, section 3):
    /// for each model job, the events from the number yardd named, read
    /// through the runner, which holds the job dirs. A job yardd has named
    /// no number for yet is asked for one with an empty batch. One batch per
    /// job is out at a time; its `log.next` moves the job on. A job that has
    /// ended, with no event left past the number yardd named, is done; a
    /// check, which has no log, is done once it has ended and yardd has
    /// answered for it.
    ///
    /// A done job whose ticket yardd says is closed, merged or not, has its
    /// directories removed by the runner (D21). One whose ticket is open,
    /// parked included, stays, and yardd is asked again about once a
    /// minute; a removal the runner refuses or that fails is tried again on
    /// the next look.
    pub(super) fn ship_logs_once(&self, link: &Link) {
        let Ok(jobs) = self.jobs(link) else {
            return;
        };
        let recheck = self.log_every * RECHECK_EVERY;
        let mut due = Vec::new();
        let mut remove = Vec::new();
        {
            let mut logs = self.lock_logs();
            logs.retain(|key, _| jobs.iter().any(|job| &job.key == key));
            for job in &jobs {
                let Some(kind) = key_kind(&job.key) else {
                    continue;
                };
                let ended = matches!(job.state, JobDirState::Ended | JobDirState::Lost);
                let check = kind == JobKind::Check;
                if job.state == JobDirState::Pending || (check && !ended) {
                    continue;
                }
                let cursor = logs.entry(job.key.clone()).or_default();
                if !cursor.refusal_checked {
                    match link.value(Message::LogRefused {
                        id: 0,
                        key: job.key.clone(),
                        mark: false,
                    }) {
                        Ok(value) => {
                            cursor.refused = value.as_bool().unwrap_or(false);
                            cursor.refusal_saved = cursor.refused;
                            cursor.refusal_checked = true;
                        }
                        Err(error) => {
                            eprintln!("yard worker: reading refused log {}: {error}", job.key);
                            continue;
                        }
                    }
                }
                if cursor.refused {
                    if !cursor.refusal_saved {
                        match link.value(Message::LogRefused {
                            id: 0,
                            key: job.key.clone(),
                            mark: true,
                        }) {
                            Ok(_) => cursor.refusal_saved = true,
                            Err(error) => {
                                eprintln!("yard worker: marking refused log {}: {error}", job.key)
                            }
                        }
                    }
                    continue;
                }
                if check && ended && cursor.next.is_some() {
                    cursor.done = true;
                }
                if cursor.done && cursor.closed {
                    remove.push(job.key.clone());
                    continue;
                }
                let waiting = cursor.asked.is_some_and(|at| at.elapsed() < LOG_ANSWER);
                if waiting {
                    continue;
                }
                if cursor.done {
                    if cursor.checked.is_some_and(|at| at.elapsed() < recheck) {
                        continue;
                    }
                    cursor.checked = Some(Instant::now());
                    due.push((job.key.clone(), None, ended));
                    continue;
                }
                let from = if check { None } else { cursor.next };
                due.push((job.key.clone(), from, ended));
            }
        }
        for key in remove {
            if let Err(error) = link.value(Message::Remove {
                id: 0,
                key: key.clone(),
            }) {
                eprintln!("yard worker: removing the job directory {key}: {error}");
            }
        }
        for (key, next, ended) in due {
            let message = match next {
                None => Message::LogAppend {
                    job: key.clone(),
                    from: 0,
                    events: Vec::new(),
                },
                Some(from) => {
                    let read = link
                        .value(Message::Events {
                            id: 0,
                            key: key.clone(),
                            from,
                            max: LOG_BATCH,
                        })
                        .and_then(|lines| {
                            serde_json::from_value::<protocol::EventLines>(lines)
                                .map_err(|e| failed(format!("the runner's events: {e}")))
                        });
                    let lines = match read {
                        Ok(lines) => lines,
                        Err(error) => {
                            eprintln!("yard worker: reading the session log of {key}: {error}");
                            continue;
                        }
                    };
                    if lines.lines.is_empty() {
                        if ended && !lines.partial {
                            self.lock_logs().entry(key).or_default().done = true;
                        }
                        continue;
                    }
                    Message::LogAppend {
                        job: key.clone(),
                        from,
                        events: lines.lines,
                    }
                }
            };
            self.lock_logs().entry(key).or_default().asked = Some(Instant::now());
            self.send(&message);
        }
    }
}
