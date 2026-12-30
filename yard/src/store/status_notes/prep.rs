//! The run a repo's role gets before its status note, so the note says what
//! was done (`docs/design/roles.md`, section 3, "The status note"; t-1772):
//! the `status_preps` rows, what such a run is given, and the note its end
//! queues.
//!
//! Edit it for: which parks and repeats are worth a run before the note, the
//! waits that leave a park alone, how the note follows the run. The run's ask
//! is `brief/status_prep.rs`.

use rusqlite::{OptionalExtension, params};

use super::failures::Repeat;
use super::{LINE_MAX, WEEK_MS, one_line, park_says};
use crate::store::parks::{Park, run_start, stop_reason};
use crate::store::{CommitmentState, OWNER, Store, StoreError, Subject, SubjectKind};
use crate::values::ids::Timestamp;
use crate::values::text::when;

/// One preparation run: `by` is who the note is for, and `note` the
/// `status_notes` row its end queued, none until then.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StatusPrep {
    pub(crate) id: i64,
    pub(crate) repo: String,
    pub(crate) role: String,
    pub(crate) by: String,
    pub(crate) at: Timestamp,
    pub(crate) note: Option<i64>,
}

/// Why a park is not the preparation run's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Left {
    /// Its own activation is queued or running, and has the whole ticket.
    ToItsRun,
    /// The owner chose it, the role stopped it itself, or it has a wait
    /// still pending.
    Waiting,
}

/// Where the waits of a park begin: the newest event a wait must have been
/// written after or at, and its time for a wait stored with no `after_seq`.
#[derive(Debug, Clone, Copy)]
struct WaitsFrom {
    seq: i64,
    at: Timestamp,
}

impl Store {
    /// The preparation run with `id`.
    pub(crate) fn status_prep(&self, id: i64) -> Result<StatusPrep, StoreError> {
        self.conn
            .query_row(
                "SELECT id, repo, role, by, at, note FROM status_preps WHERE id = ?1",
                [id],
                |row| {
                    Ok(StatusPrep {
                        id: row.get(0)?,
                        repo: row.get(1)?,
                        role: row.get(2)?,
                        by: row.get(3)?,
                        at: Timestamp(row.get(4)?),
                        note: row.get(5)?,
                    })
                },
            )
            .optional()?
            .ok_or_else(|| StoreError::Activation(format!("no preparation run {id}")))
    }

    /// The activation of `repo`'s preparation run whose note is not queued
    /// yet: it is queued or running, or it ended and the next tick queues
    /// the note.
    pub(super) fn open_status_prep(&self, repo: &str) -> Result<Option<i64>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT a.id FROM status_preps p JOIN activations a
                   ON a.subject_kind = 'status_prep' AND a.subject_id = CAST(p.id AS TEXT)
                 WHERE p.repo = ?1 AND p.note IS NULL
                 ORDER BY a.id LIMIT 1",
                [repo],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Queue `repo`'s preparation run when there is something for it, else
    /// its note. Returns the activation's id. For the caller's transaction.
    pub(super) fn queue_prep_or_note(
        &self,
        repo: &str,
        role: &str,
        by: &str,
    ) -> Result<i64, StoreError> {
        if self.prep_items(repo, role)?.is_empty() {
            return Ok(self.queue_status_note(repo, role, by)?.0);
        }
        let prep: i64 = self.conn.query_row(
            "INSERT INTO status_preps (repo, role, by, at) VALUES (?1, ?2, ?3, ?4) RETURNING id",
            params![repo, role, by, self.now().0],
            |row| row.get(0),
        )?;
        let subject = Subject::of(SubjectKind::StatusPrep, Some(prep));
        self.insert_activation(role, subject, None, false, by, None, None)
    }

    /// Queue the note preparation run `id` was for, once. A repo whose role
    /// can no longer write one keeps it owed until it can. For the
    /// transaction that ends the run.
    pub(in crate::store) fn finish_status_prep(&self, id: i64) -> Result<(), StoreError> {
        let prep = self.status_prep(id)?;
        if prep.note.is_some() {
            return Ok(());
        }
        let Ok(role) = self.status_role(&prep.repo) else {
            return Ok(());
        };
        let (_, note) = self.queue_status_note(&prep.repo, &role, &prep.by)?;
        self.conn.execute(
            "UPDATE status_preps SET note = ?2 WHERE id = ?1",
            params![id, note],
        )?;
        Ok(())
    }

    /// Queue the note of each preparation run that ended with none queued.
    pub(crate) fn queue_missed_status_notes(&self) -> Result<(), StoreError> {
        self.joined(|| {
            let missed: Vec<i64> = self
                .conn
                .prepare(
                    "SELECT p.id FROM status_preps p
                     WHERE p.note IS NULL AND NOT EXISTS
                       (SELECT 1 FROM activations a
                        WHERE a.subject_kind = 'status_prep'
                          AND a.subject_id = CAST(p.id AS TEXT)
                          AND a.state <> 'ended')
                     ORDER BY p.id",
                )?
                .query_map([], |row| row.get(0))?
                .collect::<Result<_, _>>()?;
            for id in missed {
                self.finish_status_prep(id)?;
            }
            Ok(())
        })
    }

    /// What preparation run `id` is given now, one entry for each park and
    /// each repeat.
    pub(crate) fn status_prep_items(&self, id: i64) -> Result<Vec<String>, StoreError> {
        let prep = self.status_prep(id)?;
        self.prep_items(&prep.repo, &prep.role)
    }

    /// Whether this preparation run includes a refused command to handle.
    pub fn status_prep_has_denied(&self, id: i64) -> Result<bool, StoreError> {
        let prep = self.status_prep(id)?;
        for park in self.parks()? {
            if park.reason == "denied"
                && park.taker == prep.role
                && self.in_repo(park.ticket, &prep.repo)?
                && self.park_left(&park, &prep.role)?.is_none()
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The parks `role` takes in `repo` that nothing else holds, then the
    /// repeats whose newest stop or failure the last settled note had not
    /// seen. A repeated stop goes with its park; a repeated failure stays,
    /// unless the park's own run has the ticket.
    pub(super) fn prep_items(&self, repo: &str, role: &str) -> Result<Vec<String>, StoreError> {
        let mut items = Vec::new();
        let mut left = Vec::new();
        for park in self.parks()? {
            if park.taker != role || !self.in_repo(park.ticket, repo)? {
                continue;
            }
            if let Some(why) = self.park_left(&park, role)? {
                left.push((park.ticket, why));
                continue;
            }
            items.push(format!(
                "- Park: {} {}: `{}`, since {}. {}\n",
                park.ticket,
                one_line(&self.ticket_title(park.ticket)?, LINE_MAX),
                park.reason,
                when(park.since),
                park_says(&park)
            ));
        }
        let seen = self
            .last_good_status_note(repo, None)?
            .map_or(0, |(_, through)| through.event);
        let since = Timestamp(self.now().0 - WEEK_MS);
        for repeat in self.repeats(repo, role, since)? {
            let left = left.iter().find(|(ticket, _)| *ticket == repeat.ticket);
            let theirs = match left {
                Some((_, Left::ToItsRun)) => true,
                Some((_, Left::Waiting)) => repeat.stop,
                None => false,
            };
            if repeat.newest <= seen || !repeat.marks.is_empty() || theirs {
                continue;
            }
            items.push(repeat_entry(&repeat));
        }
        Ok(items)
    }

    /// Why `park`, one `role` takes, needs nothing from a preparation run.
    fn park_left(&self, park: &Park, role: &str) -> Result<Option<Left>, StoreError> {
        let running: bool = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM activations
                            WHERE role = ?1 AND subject_kind = 'park' AND ticket = ?2
                              AND state IN ('queued', 'running'))",
            params![role, park.ticket.0],
            |row| row.get(0),
        )?;
        if running {
            return Ok(Some(Left::ToItsRun));
        }
        // The role's own stop starts no run of it (parks.md, section 2).
        let waits = self.own_stopper(park.ticket)?.as_deref() == Some(role)
            || !self
                .park_marks(park.ticket, &park.reason, false, role)?
                .is_empty()
            || self.until_waits(park)?
            || self.asked_or_promised(park, role)?;
        Ok(waits.then_some(Left::Waiting))
    }

    /// Whether a stop's pending `--until` is `park`'s. Its row stays until a
    /// dispatcher tick settles it, so it may be of a park that was released,
    /// or replaced by a stop with another reason: the stop it was set with
    /// (the first after `set_seq`, or else the newest one then) must be one
    /// of this park, with no release since.
    fn until_waits(&self, park: &Park) -> Result<bool, StoreError> {
        let Some(set) = self.pending_until_seq(park.ticket)? else {
            return Ok(false);
        };
        if !self.park_still_parked(park.ticket, set)? {
            return Ok(false);
        }
        let events = self.events(park.ticket)?;
        let is_stop =
            |event: &&crate::store::EventRow| stop_reason(&event.name, &event.payload).is_some();
        let Some(last) = events.iter().rev().find(is_stop) else {
            return Ok(true);
        };
        let with = events
            .iter()
            .filter(|event| event.seq > set)
            .find(is_stop)
            .or_else(|| events.iter().rev().find(is_stop));
        let start = run_start(&events, last, &park.reason);
        Ok(with.is_some_and(|stop| stop.seq >= start.seq))
    }

    /// Whether `park` waits on an open question to the owner on its ticket,
    /// or an open commitment of `role` on it. One recorded for an earlier
    /// park does not count: the ticket parked anew since.
    fn asked_or_promised(&self, park: &Park, role: &str) -> Result<bool, StoreError> {
        let from = self.waits_from(park)?;
        if self.asked_owner(park, from)? {
            return Ok(true);
        }
        let open = [CommitmentState::Open, CommitmentState::Fired];
        for commitment in self.commitments(Some(role), &open)? {
            let written: Option<i64> = self
                .conn
                .query_row(
                    "SELECT after_seq FROM wait_sequences
                     WHERE kind = 'commitment' AND ref = ?1",
                    [commitment.id],
                    |row| row.get(0),
                )
                .optional()?;
            let since = match written {
                Some(after) => after >= from.seq,
                None => commitment.created_at >= from.at,
            };
            if since
                && (commitment.about_ticket == Some(park.ticket)
                    || self.commitment_ticket(&commitment)? == Some(park.ticket))
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Whether a question to the owner on `park`'s ticket, its park thread
    /// or the thread it was filed from, asked since `from`, is unanswered.
    /// Each question is read, not the one item a thread shows in Needs you:
    /// a stored question can be a reply, behind an alert or an older item.
    fn asked_owner(&self, park: &Park, from: WaitsFrom) -> Result<bool, StoreError> {
        let asked: Vec<i64> = self
            .conn
            .prepare(
                "SELECT p.id FROM posts p LEFT JOIN posts r ON r.id = p.topic
                 LEFT JOIN wait_sequences w ON w.kind = 'question' AND w.ref = p.id
                 WHERE p.kind = 'question' AND p.addressee = ?1
                   AND COALESCE(w.after_seq >= ?6, p.at >= ?2)
                   AND (COALESCE(p.ticket, r.ticket) = ?3
                        OR p.topic IN (?4, ?5) OR p.id = ?5)",
            )?
            .query_map(
                params![
                    OWNER,
                    from.at.0,
                    park.ticket.0,
                    park.topic,
                    self.filing_topic(park.ticket)?,
                    from.seq
                ],
                |row| row.get(0),
            )?
            .collect::<Result<_, _>>()?;
        for id in asked {
            let topic = self.topic(id)?;
            let open = std::iter::once(&topic.root)
                .chain(&topic.replies)
                .any(|post| post.id == id && !topic.is_answered(post));
            if topic.open && open {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// From when a wait on `park`'s ticket is one of this park: the release
    /// of the park before it, or its own start when it replaced a park that
    /// nothing released.
    fn waits_from(&self, park: &Park) -> Result<WaitsFrom, StoreError> {
        let events = self.events(park.ticket)?;
        let is_stop =
            |event: &crate::store::EventRow| stop_reason(&event.name, &event.payload).is_some();
        let Some(last) = events.iter().rev().find(|event| is_stop(event)) else {
            return Ok(WaitsFrom {
                seq: 0,
                at: park.since,
            });
        };
        let start = run_start(&events, last, &park.reason);
        let before = events.iter().rev().find(|event| {
            event.seq < start.seq
                && (is_stop(event)
                    || crate::values::constants::RELEASES.contains(&event.name.as_str()))
        });
        let from = match before {
            Some(event) if is_stop(event) => Some(start),
            other => other,
        };
        Ok(from.map_or(
            WaitsFrom {
                seq: 0,
                at: Timestamp(0),
            },
            |event| WaitsFrom {
                seq: event.seq,
                at: event.at,
            },
        ))
    }

    /// Whether `activation` is a preparation run, not a note.
    pub(crate) fn is_status_prep(&self, activation: i64) -> Result<bool, StoreError> {
        Ok(self.activation(activation)?.subject()?.kind == SubjectKind::StatusPrep)
    }
}

fn repeat_entry(repeat: &Repeat) -> String {
    let reasons: Vec<&str> = repeat.reasons.iter().map(|one| one.text.as_str()).collect();
    format!(
        "- Repeat: {}. Newest: {}\n",
        repeat.says(),
        reasons.join("; ")
    )
}
