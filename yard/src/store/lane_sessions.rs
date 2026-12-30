//! A lane's author session (`docs/design/pipeline.md`, section 4): one
//! harness conversation per ticket, which the build, every repair and every
//! fix resume. A `sessions` row of kind `lane`, keyed `ticket:<id>`, with no
//! role.

use rusqlite::{OptionalExtension, Row, params};

use super::{Store, StoreError};
use crate::values::ids::{TicketId, Timestamp};

/// A `sessions` row of kind `lane`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaneSession {
    pub id: i64,
    /// The key of the newest job that ran in the session: the one a resume
    /// continues. `None` after `yard session reset`.
    pub job: Option<String>,
    /// The entry the session runs on, effort included, as the pick named
    /// it; `None` from a runner that names none.
    pub model: Option<String>,
    /// The host the session's file is on.
    pub(crate) host: Option<String>,
    /// The directory the session ran in: a harness finds a session by it.
    pub(crate) worktree: Option<String>,
    /// When its last prompt was given.
    pub(crate) prompted_at: Option<Timestamp>,
    /// The ticket revision its last prompt carried.
    pub(crate) revision: Option<i64>,
    pub(crate) compactions: i64,
    pub(crate) reset_at: Option<Timestamp>,
    /// When its last turn ended, and its transcript size then: what the
    /// session-age rule reads (docs/design/pipeline.md, section 4).
    pub last_ended_at: Option<Timestamp>,
    pub transcript: Option<crate::values::transcript::TranscriptSize>,
}

/// Where a lane's session runs: what a job must share with it to resume it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanePlace<'a> {
    pub model: Option<&'a str>,
    pub host: &'a str,
    pub worktree: &'a str,
}

const COLUMNS: &str = "id, job, model, host, worktree, prompted_at, revision, compactions, reset_at, last_ended_at, \
     transcript_tokens, transcript_estimated";

fn row_lane(row: &Row<'_>) -> rusqlite::Result<LaneSession> {
    let at = |index: usize| -> rusqlite::Result<Option<Timestamp>> {
        Ok(row.get::<_, Option<i64>>(index)?.map(Timestamp))
    };
    Ok(LaneSession {
        id: row.get(0)?,
        job: row.get(1)?,
        model: row.get(2)?,
        host: row.get(3)?,
        worktree: row.get(4)?,
        prompted_at: at(5)?,
        revision: row.get(6)?,
        compactions: row.get(7)?,
        reset_at: at(8)?,
        last_ended_at: at(9)?,
        transcript: row.get::<_, Option<i64>>(10)?.map(|tokens| {
            crate::values::transcript::TranscriptSize {
                tokens: tokens.max(0) as u64,
                estimated: row
                    .get::<_, Option<bool>>(11)
                    .ok()
                    .flatten()
                    .unwrap_or(true),
            }
        }),
    })
}

/// The key of `ticket`'s lane session.
pub fn lane_key(ticket: TicketId) -> String {
    format!("ticket:{}", ticket.0)
}

impl Store {
    /// The lane session of `ticket`, when one was started.
    pub fn lane_session(&self, ticket: TicketId) -> Result<Option<LaneSession>, StoreError> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {COLUMNS} FROM sessions WHERE kind = 'lane' AND key = ?1"),
                [lane_key(ticket)],
                row_lane,
            )
            .optional()?)
    }

    /// Give up `ticket`'s lane session: the harness refused to resume it
    /// after its job started. It keeps no job, and no reset is recorded, so
    /// the next author job starts a new session.
    pub(crate) fn lane_session_refused(&self, ticket: TicketId) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE sessions SET job = NULL WHERE kind = 'lane' AND key = ?1",
            [lane_key(ticket)],
        )?;
        Ok(())
    }

    /// Record that the job keyed `job` was given a prompt in `ticket`'s lane
    /// session, at ticket revision `revision`. A `new` session replaces what
    /// the row held: its place is `place`, and a reset is cleared. A resumed
    /// one keeps its place and moves on to `job`.
    pub fn lane_session_prompted(
        &self,
        ticket: TicketId,
        job: &str,
        place: &LanePlace<'_>,
        revision: i64,
        new: bool,
    ) -> Result<(), StoreError> {
        let now = self.now().0;
        let key = lane_key(ticket);
        let updated = match new {
            true => self.conn.execute(
                "UPDATE sessions SET job = ?2, model = ?3, host = ?4, worktree = ?5,
                     prompted_at = ?6, revision = ?7, reset_at = NULL, reset_by = NULL,
                     reset_why = NULL, compactions = 0, created_at = ?6,
                     last_ended_at = NULL, transcript_tokens = NULL,
                     transcript_estimated = NULL
                 WHERE kind = 'lane' AND key = ?1",
                params![
                    key,
                    job,
                    place.model,
                    place.host,
                    place.worktree,
                    now,
                    revision
                ],
            )?,
            false => self.conn.execute(
                "UPDATE sessions SET job = ?2, prompted_at = ?3, revision = ?4
                 WHERE kind = 'lane' AND key = ?1",
                params![key, job, now, revision],
            )?,
        };
        if updated == 0 {
            self.conn.execute(
                "INSERT INTO sessions (role, kind, key, job, model, host, worktree,
                     prompted_at, revision, created_at)
                 VALUES (NULL, 'lane', ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?6)",
                params![
                    key,
                    job,
                    place.model,
                    place.host,
                    place.worktree,
                    now,
                    revision
                ],
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testing::store;

    fn place<'a>(model: &'a str, worktree: &'a str) -> LanePlace<'a> {
        LanePlace {
            model: Some(model),
            host: "lane-1",
            worktree,
        }
    }

    #[test]
    fn a_lane_session_is_one_row_per_ticket_with_no_role() {
        let (store, _) = store();
        let ticket = TicketId(7);
        assert_eq!(store.lane_session(ticket).unwrap(), None);
        store
            .lane_session_prompted(ticket, "t7-build-1", &place("m-a", "/w/7"), 1, true)
            .unwrap();
        store
            .lane_session_prompted(ticket, "t7-fix-2", &place("m-b", "/elsewhere"), 2, false)
            .unwrap();
        let lane = store.lane_session(ticket).unwrap().unwrap();
        assert_eq!(lane.job.as_deref(), Some("t7-fix-2"));
        // A resume keeps the session's place.
        assert_eq!(lane.model.as_deref(), Some("m-a"));
        assert_eq!(lane.worktree.as_deref(), Some("/w/7"));
        assert_eq!(lane.revision, Some(2));
        let rows: i64 = store
            .conn
            .query_row(
                "SELECT COUNT(*) FROM sessions WHERE kind = 'lane' AND role IS NULL",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(rows, 1);
        // A new session replaces the place, and a reset is cleared.
        let id = lane.id;
        store
            .reset_session(id, "flywheel", "keeps a wrong idea")
            .unwrap();
        let reset = store.lane_session(ticket).unwrap().unwrap();
        assert_eq!((reset.job, reset.reset_at.is_some()), (None, true));
        store
            .lane_session_prompted(ticket, "t7-fix-3", &place("m-b", "/w/7"), 2, true)
            .unwrap();
        let lane = store.lane_session(ticket).unwrap().unwrap();
        assert_eq!(lane.id, id);
        assert_eq!(lane.model.as_deref(), Some("m-b"));
        assert_eq!(lane.reset_at, None);
        // Role sessions are read as before, the lane's among them.
        let listed = store.role_sessions(None).unwrap();
        assert!(listed.iter().any(|s| s.kind == "lane" && s.role.is_empty()));
    }
}
