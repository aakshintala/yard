//! Threads placed on a machine that is down (role-machines.md section 5):
//! which of them may move by themselves, the move `yardd` makes, and what
//! the alert on that machine already lists.
//!
//! Edit for: what makes a thread safe to move without a person. What a move
//! writes is in `role_moves.rs`; when a machine is down is the engine's.

use std::collections::BTreeSet;

use rusqlite::{OptionalExtension, params};

use super::role_moves::{MoveState, root_of};
use super::{Activation, ActivationState, Store, StoreError, Subject, YARDD};
use crate::values::host_names::shown_host;

/// Whether a thread with work on its machine may leave it unasked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Leave {
    /// It only waits, and nothing of it can be running.
    Free,
    /// A session or a helper of it may still run there.
    MayRun,
    /// A person chose its machine, or may have before yard recorded that, and
    /// it only waits.
    ByHand,
}

/// A thread of a role that waits for its machine or may be running there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostThread {
    pub role: String,
    /// `topic:<root>`.
    pub subject: String,
    pub host: String,
    pub generation: i64,
    pub leave: Leave,
}

impl Store {
    /// Every thread with queued or running work, or a helper that has not
    /// ended, by role and subject. A thread with none of these is idle and is
    /// not given.
    pub fn host_threads(&self) -> Result<Vec<HostThread>, StoreError> {
        let mut rows = self.active_activations()?;
        let mut statement = self.conn.prepare(
            "SELECT DISTINCT parent FROM jobs
             WHERE kind = 'helper' AND state IS NULL AND parent IS NOT NULL",
        )?;
        let parents = statement
            .query_map([], |row| row.get(0))?
            .collect::<Result<Vec<i64>, _>>()?;
        drop(statement);
        for parent in parents {
            rows.push(self.activation(parent)?);
        }
        let mut threads = BTreeSet::new();
        for row in rows {
            if let Some(subject) = self.placement_subject(row.subject()?)? {
                threads.insert((row.role, subject));
            }
        }
        let mut found = Vec::new();
        for (role, subject) in threads {
            found.extend(self.host_thread(&role, &subject)?);
        }
        Ok(found)
    }

    /// The thread `row` is placed by, as `topic:<root>`; `None` without one.
    pub fn thread_of(&self, row: &Activation) -> Result<Option<String>, StoreError> {
        self.placement_subject(row.subject()?)
    }

    fn host_thread(&self, role: &str, subject: &str) -> Result<Option<HostThread>, StoreError> {
        let Some(placed) = self.thread_placement(role, subject)? else {
            return Ok(None);
        };
        let root = root_of(subject)?;
        let rows = |state| self.thread_rows(role, root, state);
        // A row is marked running before its launch, so a queued one has
        // launched nothing and a running one may have, whatever was heard.
        let may_run = !rows(ActivationState::Running)?.is_empty()
            || self.helper_may_run_on(role, root, &placed.host)?
            || self.pending_role_move(role, subject)?.is_some()
            || self.unconfirmed_loss(role, subject)?
            || self.subject_attached(role, Subject::parse(subject)?, None)?;
        let by_hand: bool = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM role_hand_placements WHERE role = ?1 AND subject = ?2)",
            [role, subject],
            |found| found.get(0),
        )?;
        let leave = match (may_run, by_hand) {
            (true, _) => Leave::MayRun,
            (false, _) if rows(ActivationState::Queued)?.is_empty() => return Ok(None),
            (false, true) => Leave::ByHand,
            (false, false) => Leave::Free,
        };
        Ok(Some(HostThread {
            role: role.to_string(),
            subject: subject.to_string(),
            host: placed.host,
            generation: placed.generation,
            leave,
        }))
    }

    /// Whether a helper of the thread has not ended and is not known to run
    /// on another machine.
    fn helper_may_run_on(&self, role: &str, root: i64, host: &str) -> Result<bool, StoreError> {
        if !self.thread_helpers(role, root, true)?.is_empty() {
            return Ok(true);
        }
        for helper in self.thread_helpers(role, root, false)? {
            if self
                .slot_helper(helper.id)?
                .is_none_or(|slot| slot.host == host)
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Whether an abandoned job of the thread is not yet known to have ended.
    fn unconfirmed_loss(&self, role: &str, subject: &str) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM role_lost_jobs l JOIN role_moves m ON m.id = l.move
                            WHERE m.role = ?1 AND m.subject = ?2 AND l.reconciled_at IS NULL)",
            [role, subject],
            |found| found.get(0),
        )?)
    }

    /// Move `thread` off its machine, which is down, to `to`. False, and
    /// nothing changed, unless it is still as it was read and free to leave.
    pub fn move_off_down_host(&self, thread: &HostThread, to: &str) -> Result<bool, StoreError> {
        self.joined(|| {
            let now = self.host_thread(&thread.role, &thread.subject)?;
            if thread.leave != Leave::Free || now.as_ref() != Some(thread) || thread.host == to {
                return Ok(false);
            }
            self.host_choosable(&thread.role, to)?;
            let id = self.conn.query_row(
                "INSERT INTO role_moves (role, subject, from_host, from_generation, to_host,
                     requested_by, requested_at, state)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'pending') RETURNING id",
                params![
                    thread.role,
                    thread.subject,
                    thread.host,
                    thread.generation,
                    to,
                    YARDD,
                    self.now().0
                ],
                |row| row.get(0),
            )?;
            self.place_moved(&self.role_move(id)?, MoveState::Done)?;
            self.note_move(
                root_of(&thread.subject)?,
                format!(
                    "{} moved from {} to {}, as {1} is down and nothing of this thread ran there. \
                     Its next session starts a fresh conversation; files and unpushed work stay \
                     on {1}",
                    super::posts::role_name(&thread.role),
                    shown_host(&thread.host),
                    shown_host(to)
                ),
            )?;
            Ok(true)
        })
    }

    /// Record that a person chose the machine of `role` on `subject`.
    pub(super) fn placed_by_hand(&self, role: &str, subject: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT OR IGNORE INTO role_hand_placements (role, subject) VALUES (?1, ?2)",
            [role, subject],
        )?;
        Ok(())
    }

    /// Keep what the open alert `key` lists: the first list is the one its
    /// card was raised with, and each later one that differs is added to its
    /// topic.
    pub fn list_lost_threads(&self, key: &str, list: &str) -> Result<(), StoreError> {
        let Some(root) = self.open_alert(key)?.and_then(|a| a.post.or(a.owner)) else {
            return Ok(());
        };
        self.joined(|| {
            let listed: Option<String> = self
                .conn
                .query_row(
                    "SELECT roles FROM role_host_alert_notes WHERE root = ?1",
                    [root],
                    |row| row.get(0),
                )
                .optional()?;
            if listed.as_deref() == Some(list) {
                return Ok(());
            }
            if listed.is_some() {
                let text = self.worded_for(root, &format!("The threads are now:\n\n{list}"))?;
                self.topic_event(&self.post(root)?, Some(root), text)?;
            }
            self.conn.execute(
                "INSERT INTO role_host_alert_notes (root, roles) VALUES (?1, ?2)
                 ON CONFLICT(root) DO UPDATE SET roles = excluded.roles",
                params![root, list],
            )?;
            Ok(())
        })
    }
}
