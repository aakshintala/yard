//! Moving a role's thread to another machine (role-machines.md section 5):
//! the durable request, its confirmation, the change of placement once every
//! old process is confirmed ended, and the owner's abandonment of a lost
//! machine. Remote execution remains disabled.
//!
//! Edit for: what a move asks, holds, changes and records. The engine's
//! stops are in `activations/moves.rs`.

use rusqlite::{OptionalExtension, params};
use serde::Serialize;

use super::role_placements::{Placement, authorized};
use super::{Activation, ActivationState, Ended, Helper, Store, StoreError, Subject, YARDD};
use crate::values::authority::Actor;
use crate::values::host_names::shown_host;
use crate::values::ids::JobId;

/// The activations of role `?1` on the thread of root `?2`.
const OF_THREAD: &str = "role = ?1 AND subject_kind IN ('topic', 'post')
    AND CAST(subject_id AS INTEGER) IN (SELECT id FROM posts WHERE id = ?2 OR topic = ?2)";

/// The most activations one line of a confirmation names.
const NAMED: usize = 20;

/// What `yard role move` and its API ask for.
#[derive(Debug, Clone, Copy)]
pub struct MoveAsk<'a> {
    pub role: &'a str,
    pub subject: Subject,
    pub host: &'a str,
    /// The old machine is lost: do not wait for its confirmed stop.
    pub abandon_lost: bool,
    /// The caller has seen what a move does. Without it nothing changes.
    pub confirm: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MoveState {
    /// Requested: the old session or a helper is not yet known to have ended.
    Pending,
    Done,
    /// The old machine was written off; its processes may still run.
    Abandoned,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RoleMove {
    pub id: i64,
    pub role: String,
    /// `topic:<root>`.
    pub subject: String,
    #[serde(serialize_with = "public_host")]
    pub from_host: String,
    #[serde(serialize_with = "public_host")]
    pub to_host: String,
    pub state: MoveState,
    pub requested_by: String,
    pub requested_at: i64,
    pub finished_at: Option<i64>,
    /// Why the last stop was not confirmed.
    /// Why the last stop was not confirmed, in the runner's words. They may
    /// name a socket or a key, so no command or API prints them.
    #[serde(skip)]
    pub last_error: Option<String>,
}

fn public_host<S: serde::Serializer>(host: &str, to: S) -> Result<S::Ok, S::Error> {
    to.serialize_str(&shown_host(host))
}

impl RoleMove {
    /// The move in one line. A request is never worded as a finished move.
    pub fn words(&self) -> String {
        let to = shown_host(&self.to_host);
        let from = shown_host(&self.from_host);
        let what = format!("{} on {}", self.role, self.subject);
        match self.state {
            MoveState::Pending => {
                let why = match self.last_error {
                    Some(_) => " (its last stop was not confirmed; yardd's log says why)",
                    None => "",
                };
                format!(
                    "{what}: stop pending on {from}{why}. It moves to {to} once its session and \
                     plain helpers there are confirmed ended; nothing starts before"
                )
            }
            MoveState::Done => format!("{what}: moved from {from} to {to}"),
            MoveState::Abandoned => format!(
                "{what}: {from} abandoned as lost, placed on {to}. Its old code might still run \
                 on {from}"
            ),
        }
    }

    fn root(&self) -> Result<i64, StoreError> {
        root_of(&self.subject)
    }
}

pub(super) fn root_of(subject: &str) -> Result<i64, StoreError> {
    subject
        .strip_prefix("topic:")
        .and_then(|root| root.parse().ok())
        .ok_or_else(|| StoreError::Activation(format!("{subject} is not a thread")))
}

/// The answer to [`Store::move_role`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MoveAnswer {
    /// Nothing changed: what the caller must first confirm.
    Confirm(Vec<String>),
    Moved(RoleMove),
}

/// A job written off with a lost machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LostJob {
    pub key: String,
    /// None for a helper.
    pub activation: Option<i64>,
}

fn row_move(row: &rusqlite::Row<'_>) -> rusqlite::Result<RoleMove> {
    Ok(RoleMove {
        id: row.get(0)?,
        role: row.get(1)?,
        subject: row.get(2)?,
        from_host: row.get(3)?,
        to_host: row.get(4)?,
        state: match row.get::<_, String>(5)?.as_str() {
            "pending" => MoveState::Pending,
            "done" => MoveState::Done,
            _ => MoveState::Abandoned,
        },
        requested_by: row.get(6)?,
        requested_at: row.get(7)?,
        finished_at: row.get(8)?,
        last_error: row.get(9)?,
    })
}

const COLUMNS: &str = "id, role, subject, from_host, to_host, state, requested_by, requested_at, \
                       finished_at, last_error";

impl Store {
    /// `yard role move`: ask for a thread's role to run on another machine.
    /// A normal move stays pending until [`Store::finish_role_move`]; an
    /// abandonment of a lost machine takes effect here.
    pub fn move_role(&self, actor: &Actor, ask: &MoveAsk<'_>) -> Result<MoveAnswer, StoreError> {
        authorized(actor)?;
        // The target first: nothing stops for a move that cannot happen.
        self.known_role(ask.role)?;
        self.host_choosable(ask.role, ask.host)?;
        if self.activations_held_on(ask.host)? {
            return Err(StoreError::Activation(format!(
                "activations on {0} are held after startup failures: repair its runner and run \
                 `yard activation resume --host {0}` first",
                shown_host(ask.host)
            )));
        }
        let subject = self.placement_subject(ask.subject)?.ok_or_else(|| {
            StoreError::Activation("only a thread's role session can move".into())
        })?;
        self.joined(|| {
            let from = self.thread_placement(ask.role, &subject)?.ok_or_else(|| {
                StoreError::Activation(format!(
                    "{} has not run on {subject}: choose its machine with `yard role host {} \
                     --subject {subject} <host>`",
                    ask.role, ask.role
                ))
            })?;
            let pending = self.pending_role_move(ask.role, &subject)?;
            if pending.is_none() && from.host == ask.host {
                return Err(StoreError::Activation(format!(
                    "{} on {subject} is already placed on {}",
                    ask.role,
                    shown_host(ask.host)
                )));
            }
            // This service's own machine answers, so it is not lost.
            if ask.abandon_lost && from.host == self.routing.role_host {
                return Err(StoreError::Activation(format!(
                    "{} is this service's own machine, not a lost one: move without --abandon-lost",
                    shown_host(&from.host)
                )));
            }
            if !ask.confirm {
                return Ok(MoveAnswer::Confirm(
                    self.move_reasons(ask, &subject, &from.host)?,
                ));
            }
            let id = match pending {
                Some(pending) => {
                    self.conn.execute(
                        "UPDATE role_moves SET to_host = ?2, last_error = NULL WHERE id = ?1",
                        params![pending.id, ask.host],
                    )?;
                    pending.id
                }
                None => self.conn.query_row(
                    "INSERT INTO role_moves (role, subject, from_host, from_generation, to_host,
                         requested_by, requested_at, state)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'pending') RETURNING id",
                    params![
                        ask.role,
                        subject,
                        from.host,
                        from.generation,
                        ask.host,
                        actor.name(),
                        self.now().0
                    ],
                    |row| row.get(0),
                )?,
            };
            let asked = self.role_move(id)?;
            if ask.abandon_lost {
                self.abandon_lost(&asked)?;
            } else {
                // The engine stops it. `again`: what it was doing goes on in
                // a fresh session. A stop asked for before this one keeps
                // its own meaning.
                self.conn.execute(
                    &format!(
                        "INSERT OR IGNORE INTO role_move_stops (activation)
                         SELECT id FROM activations
                         WHERE {OF_THREAD} AND state = 'running' AND stop_requested_at IS NULL"
                    ),
                    params![ask.role, asked.root()?],
                )?;
                self.conn.execute(
                    &format!(
                        "UPDATE activations SET stop_requested_at = ?3, again = 1
                         WHERE {OF_THREAD} AND state = 'running' AND stop_requested_at IS NULL"
                    ),
                    params![ask.role, asked.root()?, self.now().0],
                )?;
            }
            Ok(MoveAnswer::Moved(self.role_move(id)?))
        })
    }

    pub(super) fn thread_placement(
        &self,
        role: &str,
        subject: &str,
    ) -> Result<Option<Placement>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT host, generation FROM role_placements WHERE role = ?1 AND subject = ?2",
                [role, subject],
                |row| {
                    Ok(Placement {
                        host: row.get(0)?,
                        generation: row.get(1)?,
                    })
                },
            )
            .optional()?)
    }

    pub fn role_move(&self, id: i64) -> Result<RoleMove, StoreError> {
        Ok(self.conn.query_row(
            &format!("SELECT {COLUMNS} FROM role_moves WHERE id = ?1"),
            [id],
            row_move,
        )?)
    }

    pub(super) fn pending_role_move(
        &self,
        role: &str,
        subject: &str,
    ) -> Result<Option<RoleMove>, StoreError> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT {COLUMNS} FROM role_moves
                     WHERE role = ?1 AND subject = ?2 AND state = 'pending'"
                ),
                [role, subject],
                row_move,
            )
            .optional()?)
    }

    pub fn pending_role_moves(&self) -> Result<Vec<RoleMove>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM role_moves WHERE state = 'pending' ORDER BY id"
        ))?;
        let rows = statement.query_map([], row_move)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Whether a requested move holds `row`: its old session might still
    /// run, so nothing starts on its thread.
    pub fn held_by_move(&self, row: &Activation) -> Result<bool, StoreError> {
        let any: bool = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM role_moves WHERE role = ?1 AND state = 'pending')",
            [&row.role],
            |found| found.get(0),
        )?;
        if !any {
            return Ok(false);
        }
        match self.placement_subject(row.subject()?)? {
            Some(subject) => Ok(self.pending_role_move(&row.role, &subject)?.is_some()),
            None => Ok(false),
        }
    }

    pub(super) fn thread_rows(
        &self,
        role: &str,
        root: i64,
        state: ActivationState,
    ) -> Result<Vec<i64>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT id FROM activations WHERE {OF_THREAD} AND state = ?3 ORDER BY id"
        ))?;
        let rows =
            statement.query_map(params![role, root, super::text(&state)?], |row| row.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The running helpers of the thread's activations: the plain ones a move
    /// stops, or the slot and edit ones, which keep their own lifecycle on
    /// the machine they run on.
    pub(super) fn thread_helpers(
        &self,
        role: &str,
        root: i64,
        plain: bool,
    ) -> Result<Vec<Helper>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT id FROM jobs WHERE kind = 'helper' AND state IS NULL
               AND (slot_repo IS NULL AND edit IS NULL) = ?3
               AND parent IN (SELECT id FROM activations WHERE {OF_THREAD}) ORDER BY id"
        ))?;
        let ids = statement
            .query_map(params![role, root, plain], |row| row.get(0))?
            .collect::<Result<Vec<i64>, _>>()?;
        drop(statement);
        ids.into_iter().map(|id| self.helper(JobId(id))).collect()
    }

    /// The plain helpers `asked` waits for that no running activation will
    /// stop: kept ones, whose session has ended.
    pub fn kept_helpers_of_move(&self, asked: &RoleMove) -> Result<Vec<Helper>, StoreError> {
        let root = asked.root()?;
        let running = self.thread_rows(&asked.role, root, ActivationState::Running)?;
        let mut helpers = self.thread_helpers(&asked.role, root, true)?;
        helpers.retain(|helper| {
            helper
                .parent
                .is_none_or(|activation| !running.contains(&activation))
        });
        Ok(helpers)
    }

    /// A kept helper a move stopped is owed no reading.
    pub fn drop_moved_helper(&self, job: JobId) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE commitments SET state = 'dropped', closed_at = ?2, closed_by = ?3,
                 closed_text = 'its thread moved to another machine'
             WHERE subject_kind IS NOT NULL AND trigger = ?1 AND state = 'open'",
            params![super::fact_triggers::job_ended(job), self.now().0, YARDD],
        )?;
        Ok(())
    }

    /// Whether only a move asked running activation `id` to stop.
    pub fn stopped_by_move(&self, id: i64) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM role_move_stops WHERE activation = ?1)",
            [id],
            |found| found.get(0),
        )?)
    }

    /// Whether helper `id` is a slot or edit one, which a move leaves alone.
    pub fn helper_placed(&self, id: JobId) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            "SELECT slot_repo IS NOT NULL OR edit IS NOT NULL FROM jobs WHERE id = ?1",
            [id.0],
            |found| found.get(0),
        )?)
    }

    /// Unbind helper `key`'s token from its activation, so that it stays
    /// good when a move ends that activation.
    pub(super) fn detach_helper_tokens(&self, key: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE tokens SET activation_id = NULL WHERE identity = ?1",
            [format!("helper:{key}")],
        )?;
        Ok(())
    }

    /// [`Store::detach_helper_tokens`] for each placed helper of `activation`,
    /// when a move is what stops it.
    pub(super) fn keep_placed_helpers(&self, activation: i64) -> Result<(), StoreError> {
        if !self.stopped_by_move(activation)? {
            return Ok(());
        }
        for helper in self.helpers(activation, true)? {
            if self.helper_placed(helper.id)? {
                self.detach_helper_tokens(&helper.key)?;
            }
        }
        Ok(())
    }

    /// Why a stop of `id`'s old processes was not confirmed: it stays pending.
    pub fn role_move_unconfirmed(&self, id: i64, why: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE role_moves SET last_error = ?2
             WHERE id = ?1 AND state = 'pending' AND last_error IS NOT ?2",
            params![id, why],
        )?;
        Ok(())
    }

    /// [`Store::role_move_unconfirmed`] for the move that stops `row`.
    pub fn role_move_stop_failed(&self, row: &Activation, why: &str) -> Result<(), StoreError> {
        let Some(subject) = self.placement_subject(row.subject()?)? else {
            return Ok(());
        };
        match self.pending_role_move(&row.role, &subject)? {
            Some(asked) => self.role_move_unconfirmed(asked.id, why),
            None => Ok(()),
        }
    }

    /// Change the placement of pending move `id` once no session and no
    /// plain helper of its thread is left. False while one is.
    pub fn finish_role_move(&self, id: i64) -> Result<bool, StoreError> {
        self.joined(|| {
            let asked = self.role_move(id)?;
            let root = asked.root()?;
            if asked.state != MoveState::Pending
                || !self
                    .thread_rows(&asked.role, root, ActivationState::Running)?
                    .is_empty()
                || !self.thread_helpers(&asked.role, root, true)?.is_empty()
            {
                return Ok(false);
            }
            // The service's machine may have changed since the request.
            self.host_choosable(&asked.role, &asked.to_host)?;
            self.place_moved(&asked, MoveState::Done)?;
            self.note_move(
                root,
                format!(
                    "{} moved from {} to {}. Its next session starts a fresh conversation; files \
                     and unpushed work stay on {1}",
                    super::posts::role_name(&asked.role),
                    shown_host(&asked.from_host),
                    shown_host(&asked.to_host)
                ),
            )?;
            Ok(true)
        })
    }

    /// Write the thread's new placement, start its conversation afresh and
    /// place what has not started. The new generation fences the old one.
    pub(super) fn place_moved(&self, asked: &RoleMove, state: MoveState) -> Result<(), StoreError> {
        let root = asked.root()?;
        let now = self.now().0;
        if asked.requested_by != YARDD {
            self.placed_by_hand(&asked.role, &asked.subject)?;
        }
        self.conn.execute(
            "UPDATE role_placements SET host = ?3, generation = generation + 1
             WHERE role = ?1 AND subject = ?2",
            params![asked.role, asked.subject, asked.to_host],
        )?;
        self.conn.execute(
            &format!(
                "UPDATE sessions SET job = NULL, reset_at = ?3, reset_by = ?4, reset_why = ?5
                 WHERE id IN (SELECT session_id FROM activations WHERE {OF_THREAD})"
            ),
            params![
                asked.role,
                root,
                now,
                asked.requested_by,
                format!("moved to {}", shown_host(&asked.to_host))
            ],
        )?;
        for row in self.thread_rows(&asked.role, root, ActivationState::Queued)? {
            // A queued row launched nothing, so a route bound for a start
            // that did not happen leads to no job.
            self.revoke_activation_tokens(row)?;
            self.conn
                .execute("DELETE FROM role_routes WHERE activation = ?1", [row])?;
            self.conn.execute(
                "UPDATE activation_placements SET (host, generation) =
                     (SELECT host, generation FROM role_placements WHERE role = ?2 AND subject = ?3)
                 WHERE activation = ?1",
                params![row, asked.role, asked.subject],
            )?;
        }
        self.conn.execute(
            "UPDATE role_moves SET state = ?2, finished_at = ?3, last_error = NULL WHERE id = ?1",
            params![asked.id, super::text(&state)?, now],
        )?;
        Ok(())
    }

    pub(super) fn note_move(&self, root: i64, body: String) -> Result<(), StoreError> {
        self.topic_event(&self.post(root)?, Some(root), body)?;
        Ok(())
    }

    /// Write off the machine `asked` leaves. Nothing there is known to have
    /// ended, so its credentials go and the old generation is fenced before
    /// a fresh session may start.
    fn abandon_lost(&self, asked: &RoleMove) -> Result<(), StoreError> {
        let root = asked.root()?;
        let now = self.now().0;
        let running = self.thread_rows(&asked.role, root, ActivationState::Running)?;
        let mut owed = Vec::new();
        for id in running {
            // Messages the lost session never confirmed go to the next one.
            self.end_pending_sends(id)?;
            self.end_owner_messages(id, None)?;
            let row = self.activation(id)?;
            // As `end_activation` holds it: nothing starts for a stopped run
            // with no event since, nor beside an attached session.
            let restart: bool = self.conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM activation_role_restarts WHERE activation = ?1)",
                [id],
                |found| found.get(0),
            )?;
            if (row.stop_requested_at.is_none() || row.again || restart)
                && !self.subject_attached(&row.role, row.subject()?, row.ticket)?
            {
                owed.push(row.clone());
            }
            self.conn.execute(
                "DELETE FROM activation_role_restarts WHERE activation = ?1",
                [id],
            )?;
            self.conn.execute(
                "UPDATE activations SET state = 'ended', end_reason = 'stopped', ended_at = ?2,
                     usage_unknown = 1 WHERE id = ?1",
                params![id, now],
            )?;
            self.lose_job(asked.id, &row.job_key(), Some(id))?;
            self.revoke_activation_tokens(id)?;
        }
        for helper in self.thread_helpers(&asked.role, root, true)? {
            self.lose_job(asked.id, &helper.key, None)?;
            self.drop_moved_helper(helper.id)?;
            self.finish_helper(
                helper.id,
                crate::values::runner::JobState::Failed,
                "",
                (None, &Default::default()),
                Some("its machine was abandoned as lost"),
            )?;
        }
        // Their jobs stay theirs to end, but no credential on the lost
        // machine outlives it.
        for helper in self.thread_helpers(&asked.role, root, false)? {
            let there = self
                .slot_helper(helper.id)?
                .is_none_or(|slot| slot.host == asked.from_host);
            match there {
                true => self.revoke_helper_tokens(&helper.key)?,
                false => self.detach_helper_tokens(&helper.key)?,
            }
        }
        self.place_moved(asked, MoveState::Abandoned)?;
        for row in owed {
            let waiting: Option<i64> = self
                .conn
                .query_row(
                    &format!(
                        "SELECT id FROM activations
                         WHERE {OF_THREAD} AND state = 'queued' AND standup IS ?3 LIMIT 1"
                    ),
                    params![row.role, root, row.standup],
                    |found| found.get(0),
                )
                .optional()?;
            if waiting.is_none() {
                let next = self.insert_activation(
                    &row.role,
                    row.subject()?,
                    row.ticket,
                    row.uncapped,
                    YARDD,
                    None,
                    row.standup,
                )?;
                self.carry_owner_cause(row.id, next, true)?;
            }
        }
        self.note_move(
            root,
            format!(
                "{} abandoned {} as lost, and {} now runs on {}. Warning: its old code might still \
                 run on {1}. Its credentials are revoked, and anything it still reports is kept as \
                 history only",
                super::posts::role_name(&asked.requested_by),
                shown_host(&asked.from_host),
                super::posts::role_name(&asked.role),
                shown_host(&asked.to_host)
            ),
        )
    }

    fn lose_job(&self, asked: i64, key: &str, activation: Option<i64>) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT OR IGNORE INTO role_lost_jobs (key, move, activation) VALUES (?1, ?2, ?3)",
            params![key, asked, activation],
        )?;
        Ok(())
    }

    /// The abandoned jobs no runner has yet confirmed ended.
    pub fn lost_jobs(&self) -> Result<Vec<LostJob>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT key, activation FROM role_lost_jobs WHERE reconciled_at IS NULL ORDER BY key",
        )?;
        let rows = statement.query_map([], |row| {
            Ok(LostJob {
                key: row.get(0)?,
                activation: row.get(1)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// `lost` is confirmed ended. What it reported late is its old
    /// activation's log and usage, and settles nothing.
    pub fn reconcile_lost_job(
        &self,
        lost: &LostJob,
        ended: Option<&Ended>,
    ) -> Result<(), StoreError> {
        self.joined(|| {
            if let (Some(id), Some(ended)) = (lost.activation, ended) {
                let figure = |value: Option<u64>| value.map(|value| value as i64);
                self.conn.execute(
                    "UPDATE activations SET log = ?2, tokens = ?3, usage_unknown = ?4,
                         tokens_in = ?5, tokens_out = ?6, cache_read = ?7, cache_write = ?8,
                         wall_ms = ?9, cost_usd = ?10, cost_per_session = ?11, last_context = ?12
                     WHERE id = ?1 AND state = 'ended'",
                    params![
                        id,
                        ended.log,
                        figure(ended.tokens),
                        ended.tokens.is_none(),
                        figure(ended.tokens_in),
                        figure(ended.tokens_out),
                        figure(ended.cache_read),
                        figure(ended.cache_write),
                        figure(ended.wall_ms),
                        ended.cost_usd,
                        ended.cost_per_session,
                        figure(ended.last_context),
                    ],
                )?;
            }
            self.conn.execute(
                "UPDATE role_lost_jobs SET reconciled_at = ?2 WHERE key = ?1",
                params![lost.key, self.now().0],
            )?;
            Ok(())
        })
    }

    /// What the caller confirms before `ask` changes anything.
    fn move_reasons(
        &self,
        ask: &MoveAsk<'_>,
        subject: &str,
        from: &str,
    ) -> Result<Vec<String>, StoreError> {
        let root = root_of(subject)?;
        let (from, to) = (shown_host(from), shown_host(ask.host));
        let mut reasons = match ask.abandon_lost {
            true => vec![
                format!(
                    "{from} is treated as lost: nothing waits for its session or helpers to end. \
                     Warning: that code might still run there"
                ),
                "Its credentials are revoked, which does not prove its processes ended. Anything \
                 it still reports is kept as history only"
                    .to_string(),
            ],
            false => vec![format!(
                "Its session and plain helpers on {from}, kept ones too, are stopped. It moves to \
                 {to} only once all are confirmed ended; until then the stop is pending and \
                 nothing starts"
            )],
        };
        reasons.push(format!(
            "The next session on {to} starts a fresh conversation with a full brief"
        ));
        reasons.push(format!(
            "Logs already uploaded stay readable. Files and unpushed work stay on {from}'s disk"
        ));
        let mut missing = Vec::new();
        for id in self.thread_rows(ask.role, root, ActivationState::Ended)? {
            let log = self.activation(id)?.log;
            if log
                .as_deref()
                .and_then(crate::local_effects::transcript_bytes)
                .is_none()
            {
                missing.push(format!("A-{id}"));
            }
        }
        if !missing.is_empty() {
            let more = missing.len().saturating_sub(NAMED);
            // The newest are the ones a reader looks for.
            let named = missing.split_off(more).join(", ");
            let more = match more {
                0 => String::new(),
                more => format!(" and {more} older"),
            };
            reasons.push(format!("Logs not available: {named}{more}"));
        }
        let remaining: Vec<String> = self
            .thread_helpers(ask.role, root, false)?
            .iter()
            .map(|helper| format!("job {}", helper.id.0))
            .collect();
        if !remaining.is_empty() {
            reasons.push(format!(
                "Slot and edit helpers do not move and keep their own lifecycle on the machine \
                 they run on: {}",
                remaining.join(", ")
            ));
        }
        Ok(reasons)
    }
}

#[cfg(test)]
mod tests;
