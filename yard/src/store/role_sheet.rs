//! What a role's sheet reads of its jobs (console-api.md, `GET
//! /api/roles/{name}`): the state and why it is stuck, the running jobs with
//! their subjects in words, the queued count, and the total of its threads
//! with the owner. Every read is bounded by open items or by one job's sweep.
//!
//! Edit it for: a new cause of being stuck, or what a job's subject reads as.

use crate::store::SweepItem;
use rusqlite::{OptionalExtension, params};
use serde::Serialize;

use super::posts::{first_line, fit_headline};
use super::{Activation, RoleState, Store, StoreError, Subject, SubjectKind, Wake};
use crate::types::{TicketId, Timestamp};

/// How long a job may stay queued, with none of its role's running, before
/// the role is stuck.
const STUCK_QUEUED_MS: i64 = 10 * 60 * 1000;

/// The words for a job nothing better is known of.
const ITS_WORK: &str = "Its work";

/// Why a role is stuck. The newest ended job's outcome wins over the wait.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum StuckCause {
    Failed,
    Timeout,
    Waited,
}

/// What a role's jobs say of it now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RoleJobs {
    pub(crate) state: RoleState,
    /// Why, when `state` is stuck.
    pub(crate) cause: Option<StuckCause>,
    /// When the newest job ended, for an idle role that has had one.
    pub(crate) idle_since: Option<Timestamp>,
}

/// One running job as a role's sheet lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct SheetJob {
    /// What it is about, in words, at most 140 bytes.
    pub(crate) subject: String,
    pub(crate) started_at: Timestamp,
    /// The ticket the words name, for the app to link.
    #[serde(serialize_with = "ticket_name")]
    pub(crate) ticket: Option<TicketId>,
    /// The post or thread the words name, when no ticket is; a sweep of one
    /// alert gives both.
    pub(crate) post: Option<i64>,
}

fn ticket_name<S: serde::Serializer>(
    ticket: &Option<TicketId>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    ticket
        .map(|ticket| ticket.to_string())
        .serialize(serializer)
}

/// What a job's subject reads as, with what the app links it to.
struct Words {
    text: String,
    ticket: Option<TicketId>,
    post: Option<i64>,
}

impl Words {
    fn bare(text: &str) -> Words {
        Words {
            text: text.to_string(),
            ticket: None,
            post: None,
        }
    }
}

impl Store {
    /// `role`'s state from its activations, each read by index: any running
    /// is working, else stuck when the newest ended one failed or timed out
    /// or one has been queued too long, else idle.
    pub(crate) fn role_jobs(&self, role: &str) -> Result<RoleJobs, StoreError> {
        let (running, queued): (bool, Option<i64>) = self.conn.query_row(
            "SELECT
               EXISTS (SELECT 1 FROM activations WHERE role = ?1 AND state = 'running'),
               (SELECT MIN(queued_at) FROM activations INDEXED BY activations_role_queued
                WHERE role = ?1 AND state = 'queued')",
            [role],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let last: Option<(Option<String>, Option<i64>)> = self
            .conn
            .query_row(
                "SELECT end_reason, ended_at FROM activations INDEXED BY activations_role_ended
                 WHERE role = ?1 AND state = 'ended'
                 ORDER BY ended_at DESC, id DESC LIMIT 1",
                [role],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let outcome = last.as_ref().and_then(|(reason, _)| reason.as_deref());
        let cause = match outcome {
            _ if running => None,
            Some("failed") => Some(StuckCause::Failed),
            Some("timeout") => Some(StuckCause::Timeout),
            _ => queued
                .filter(|at| self.now().0 - at > STUCK_QUEUED_MS)
                .map(|_| StuckCause::Waited),
        };
        let state = if running {
            RoleState::Working
        } else if cause.is_some() {
            RoleState::Stuck
        } else {
            RoleState::Idle
        };
        let idle_since = match state {
            RoleState::Idle => last.and_then(|(_, at)| at).map(Timestamp),
            _ => None,
        };
        Ok(RoleJobs {
            state,
            cause,
            idle_since,
        })
    }

    /// How many of `role`'s jobs are queued.
    pub(crate) fn queued_jobs(&self, role: &str) -> Result<u64, StoreError> {
        let count: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM activations INDEXED BY activations_role_queued
             WHERE role = ?1 AND state = 'queued'",
            [role],
            |row| row.get(0),
        )?;
        Ok(count.max(0) as u64)
    }

    /// `role`'s running jobs, the earliest started first.
    pub(crate) fn running_jobs(&self, role: &str) -> Result<Vec<SheetJob>, StoreError> {
        let mut running = self.running_activations()?;
        running.retain(|job| job.role == role);
        running.sort_by_key(|job| (job.started_at.unwrap_or(job.queued_at).0, job.id));
        running
            .iter()
            .map(|job| {
                let words = self.job_words(job)?;
                Ok(SheetJob {
                    subject: fit_headline(&words.text),
                    started_at: job.started_at.unwrap_or(job.queued_at),
                    ticket: words.ticket,
                    post: words.post,
                })
            })
            .collect()
    }

    /// How many threads `member` shares with the owner, open or not, as the
    /// count the topic keys' triggers keep.
    pub(crate) fn role_thread_total(&self, member: &str) -> Result<u64, StoreError> {
        let total: Option<i64> = self
            .conn
            .query_row(
                "SELECT total FROM role_thread_totals WHERE member = ?1",
                [member],
                |row| row.get(0),
            )
            .optional()?;
        Ok(total.unwrap_or(0).max(0) as u64)
    }

    /// What `job` is about: its thread, post or promise, whichever ticket
    /// that is on, or what its sweep covers; else its ticket (D-1424-1).
    fn job_words(&self, job: &Activation) -> Result<Words, StoreError> {
        let subject: Subject = job.subject()?;
        let words = match (subject.kind, subject.id, subject.wake) {
            (SubjectKind::Topic, Some(id), _) => {
                let topic = self.topic_head(id)?;
                Words {
                    text: topic.title(),
                    ticket: None,
                    post: Some(topic.root.id),
                }
            }
            (SubjectKind::Post, Some(id), _) => self.post_words(id)?,
            (SubjectKind::Due, Some(id), Some(Wake::Post)) => self.post_words(id)?,
            // A repeating promise's fire names its due post, whose headline
            // is yard's own template: the promise's words stand for it.
            (SubjectKind::Due, Some(id), Some(Wake::Fire)) => match self.fire_commitment(id)? {
                Some(promise) => Words::bare(first_line(&promise.text)),
                None => self.post_words(id)?,
            },
            (SubjectKind::Due, Some(id), None) => {
                Words::bare(first_line(&self.commitment(id)?.text))
            }
            (SubjectKind::Due, Some(batch), Some(Wake::Reminders)) => {
                match self.current_reminders(batch)?.as_slice() {
                    [one] => Words::bare(first_line(&one.text)),
                    [] => Words::bare("Its reminders"),
                    many => Words::bare(&format!("{} reminders", many.len())),
                }
            }
            (SubjectKind::Due, Some(batch), Some(Wake::Sweep)) => {
                match self.current_sweep_items(batch)?.as_slice() {
                    [SweepItem::Reminder(one) | SweepItem::Fire(_, one)] => {
                        Words::bare(first_line(&one.text))
                    }
                    [SweepItem::Alert(post)] => self.post_words(*post)?,
                    [SweepItem::Stop { ticket, .. }] => self.ticket_words(*ticket)?,
                    [] => Words::bare("Its sweep"),
                    many => Words::bare(&format!(
                        "{} stopped tickets, reminders and alerts",
                        many.len()
                    )),
                }
            }
            (SubjectKind::Alerts, Some(batch), _) => self.sweep_words(batch)?,
            (kind, _, _) => match (job.ticket, kind) {
                (Some(ticket), _) => self.ticket_words(ticket)?,
                (None, SubjectKind::Improve) => Words::bare("Its improvement work"),
                (None, SubjectKind::Status) => Words::bare("Its status note"),
                (None, SubjectKind::StatusPrep) => Words::bare("Its work before a status note"),
                (None, _) => Words::bare(ITS_WORK),
            },
        };
        if words.text.trim().is_empty() {
            if let Some(ticket) = job.ticket {
                return self.ticket_words(ticket);
            }
            return Ok(Words {
                text: ITS_WORK.to_string(),
                ..words
            });
        }
        Ok(words)
    }

    fn ticket_words(&self, id: TicketId) -> Result<Words, StoreError> {
        Ok(Words {
            text: format!("{id} {}", self.ticket(id)?.title),
            ticket: Some(id),
            post: None,
        })
    }

    fn post_words(&self, id: i64) -> Result<Words, StoreError> {
        Ok(Words {
            text: self.post(id)?.headline(),
            ticket: None,
            post: Some(id),
        })
    }

    /// A sweep as what its frozen alerts cover: "Checking stopped tickets,
    /// hosts". A sweep of one alert links it.
    fn sweep_words(&self, batch: i64) -> Result<Words, StoreError> {
        let members = self.alert_batch_members(batch)?;
        let Some(&first) = members.first() else {
            return Ok(Words::bare(ITS_WORK));
        };
        let mut covers: Vec<&str> = Vec::new();
        for &post in &members {
            if let Some(word) = self.alert_covers(post)?
                && !covers.contains(&word)
            {
                covers.push(word);
            }
        }
        let text = match covers.is_empty() {
            true => self.post(first)?.headline(),
            false => format!("Checking {}", covers.join(", ")),
        };
        let alone = members.len() == 1;
        let ticket = match alone {
            true => self.post(first)?.ticket,
            false => None,
        };
        Ok(Words {
            text,
            ticket,
            post: alone.then_some(first),
        })
    }

    /// What the alert post `post` is about, when a record of it says.
    fn alert_covers(&self, post: i64) -> Result<Option<&'static str>, StoreError> {
        let record: Option<String> = self
            .conn
            .query_row(
                "SELECT kind FROM alert_records WHERE post = ?1 ORDER BY kind DESC LIMIT 1",
                [post],
                |row| row.get(0),
            )
            .optional()?;
        match record.as_deref() {
            Some("park") => return Ok(Some("stopped tickets")),
            Some("job") => return Ok(Some("failed jobs")),
            Some("finding") => return Ok(Some("open findings")),
            _ => {}
        }
        if let Some(alert) = self.alert_of_post(post)? {
            return Ok(kind_covers(&alert.kind));
        }
        let key: Option<String> = self
            .conn
            .query_row(
                "SELECT key FROM conditions WHERE alert = ?1
                 UNION ALL SELECT key FROM alert_copies WHERE post = ?1 LIMIT 1",
                params![post],
                |row| row.get(0),
            )
            .optional()?;
        let Some(key) = key else {
            return Ok(None);
        };
        if key.starts_with("stall:") || key.starts_with("churn:") {
            return Ok(Some("stopped tickets"));
        }
        if key.starts_with("idle:") {
            return Ok(Some("hosts"));
        }
        Ok(self
            .open_alert(&key)?
            .and_then(|alert| kind_covers(&alert.kind)))
    }
}

/// What an [`super::alerts::AlertKind`] word covers.
fn kind_covers(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "stale_park" => "stopped tickets",
        "activation_failed" => "failed jobs",
        "host" => "hosts",
        "github_repo" | "ci_queued" => "GitHub and CI",
        "token_cap" => "token caps",
        _ => return None,
    })
}

#[cfg(test)]
mod tests;
