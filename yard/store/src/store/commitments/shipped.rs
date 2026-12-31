//! `release:<ticket>`: a published release holds the ticket's merge
//! (`docs/design/roles.md`, section 2a). The dispatcher reads the releases
//! and fires here.
//!
//! Holds: the open waits on releases, what each waits for, its failed reads
//! in a row, and its firing.
//!
//! Edit it for: which commitments wait on a release.

use std::collections::HashMap;

use rusqlite::{OptionalExtension, params};

use super::{CommitmentState, Counts, Trigger, text_of};
use crate::store::{Store, StoreError, Subject, SubjectKind, TicketState};
use crate::values::ids::TicketId;

/// The failed reads in a row after which the role is told.
const FAILURES_TOLD: i64 = 3;

/// What a `release:` wait on a ticket has to look at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseTarget {
    pub repo: String,
    pub closed: bool,
    /// The merge commit; `None` until it merges.
    pub merge: Option<String>,
}

/// One open `release:` commitment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseWait {
    pub id: i64,
    pub ticket: TicketId,
    pub counts: Counts,
    pub target: ReleaseTarget,
}

impl Store {
    pub fn release_target(&self, ticket: TicketId) -> Result<ReleaseTarget, StoreError> {
        let row = self.ticket(ticket)?;
        let merge = self
            .conn
            .query_row(
                "SELECT json_extract(payload, '$.commit') FROM events
                 WHERE ticket_id = ?1 AND name = 'merge.done' ORDER BY seq DESC LIMIT 1",
                [ticket.0],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten();
        Ok(ReleaseTarget {
            repo: row.repo,
            closed: row.state == TicketState::Closed,
            merge,
        })
    }

    /// The open commitments that wait for a release.
    pub fn release_waits(&self) -> Result<Vec<ReleaseWait>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT id, trigger FROM commitments
             WHERE state = ?1 AND trigger LIKE 'release:%' ORDER BY id",
        )?;
        let rows = statement.query_map(params![text_of(CommitmentState::Open)?], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut waits = Vec::new();
        for row in rows {
            let (id, written) = row?;
            if let Trigger::Released { ticket, counts } = Trigger::parse(&written)? {
                waits.push(ReleaseWait {
                    id,
                    ticket,
                    counts,
                    target: self.release_target(ticket)?,
                });
            }
        }
        Ok(waits)
    }

    /// The releases the wait `id` has compared and found not to hold its
    /// merge: each tag, with the commit it pointed at then.
    pub fn release_compared(&self, id: i64) -> Result<HashMap<String, String>, StoreError> {
        let mut statement = self
            .conn
            .prepare("SELECT tag, sha FROM release_compared WHERE commitment_id = ?1")?;
        let rows = statement.query_map([id], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Keep `compared` for the wait `id`, writing only what is new or moved.
    pub fn keep_release_compared(
        &self,
        id: i64,
        compared: &HashMap<String, String>,
    ) -> Result<(), StoreError> {
        let kept = self.release_compared(id)?;
        self.joined(|| {
            for (tag, sha) in compared {
                if kept.get(tag) != Some(sha) {
                    self.conn.execute(
                        "INSERT INTO release_compared (commitment_id, tag, sha)
                         VALUES (?1, ?2, ?3)
                         ON CONFLICT (commitment_id, tag) DO UPDATE SET sha = excluded.sha",
                        params![id, tag, sha],
                    )?;
                }
            }
            Ok(())
        })
    }

    /// Fire the `release:` commitment `id` with `line`, unless it was ended
    /// while GitHub was read.
    pub fn fire_released(&self, id: i64, line: &str) -> Result<(), StoreError> {
        self.joined(|| {
            let commitment = self.commitment(id)?;
            if commitment.state == CommitmentState::Open {
                self.fire(&commitment, line, None)?;
            }
            Ok(())
        })
    }

    /// Record that a read for the wait `id` worked: its failures in a row
    /// start again. Writes nothing when it had none.
    pub fn release_read(&self, id: i64) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE release_waits SET failures = 0 WHERE commitment_id = ?1 AND failures > 0",
            [id],
        )?;
        Ok(())
    }

    /// Count a failed read for the wait `id`. The third in a row posts
    /// `line` to the role as a `due` post, once; the commitment stays open.
    pub fn release_read_failed(&self, id: i64, line: &str) -> Result<(), StoreError> {
        self.joined(|| {
            let commitment = self.commitment(id)?;
            if commitment.state != CommitmentState::Open {
                return Ok(());
            }
            let (failures, told): (i64, bool) = self.conn.query_row(
                "INSERT INTO release_waits (commitment_id, failures, told) VALUES (?1, 1, 0)
                 ON CONFLICT (commitment_id) DO UPDATE SET failures = failures + 1
                 RETURNING failures, told",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            if failures < FAILURES_TOLD || told {
                return Ok(());
            }
            let post = self.post_due(&commitment, line, None, self.now())?;
            self.conn.execute(
                "UPDATE release_waits SET told = 1 WHERE commitment_id = ?1",
                [id],
            )?;
            let subject = Subject::of(SubjectKind::Due, Some(id));
            self.activate_on_fire(&commitment.role, subject, post.ticket)
        })
    }
}
