//! Why a ticket waited (`docs/design/worker.md`, section 6b): `ticket_waits`
//! holds each stretch a ready ticket spent waiting, with the one limit that
//! held it, and `yardd_runs` the time each run of `yardd` recorded, so a
//! window's waiting can be summed and what was not recorded said.

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::{OptionalExtension, params};

use super::rounds::nearest_rank;
use super::{Store, StoreError};
use crate::values::ids::{TicketId, Timestamp};

/// The one limit a ticket waited on: a closed list, so a refusal `yardd`
/// gains later gets a name here before it merges.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Reason {
    LaneCap,
    Outranked,
    RepoLanes,
    /// The repo's open ticket pull requests are at its lane count (order.md
    /// section 3, Open pull requests limit new starts).
    OpenPrs,
    /// Work in progress is at `started_limit` (order.md section 3, Work in
    /// progress limits new starts).
    StartedLimit,
    JobCap,
    BuildSlot,
    Memory,
    Disk,
    Cpu,
    Host,
    /// The rented host its worktree is on is asleep or starting.
    HostWaking,
    /// The rented host's money for the month is used up, or its price can't be
    /// paid now.
    HostSpend,
    NoTools,
    Paused,
    Sweep,
    Spend,
    Backoff,
    Ci,
    CiQueued,
    Github,
    MainRed,
    Merge,
    MergeLock,
    OwnLimit,
    NoModel,
    /// A dispatch stop on the host keeps the step's entries out (models.md,
    /// amendment 2026-12-11).
    DispatchStopped,
    Pass,
    Tick,
}

impl Reason {
    #[cfg(any(test, feature = "test-support"))]
    pub const ALL: [Reason; 29] = [
        Reason::LaneCap,
        Reason::Outranked,
        Reason::RepoLanes,
        Reason::OpenPrs,
        Reason::StartedLimit,
        Reason::JobCap,
        Reason::BuildSlot,
        Reason::Memory,
        Reason::Disk,
        Reason::Cpu,
        Reason::Host,
        Reason::HostWaking,
        Reason::HostSpend,
        Reason::NoTools,
        Reason::Paused,
        Reason::Sweep,
        Reason::Spend,
        Reason::Backoff,
        Reason::Ci,
        Reason::CiQueued,
        Reason::Github,
        Reason::MainRed,
        Reason::Merge,
        Reason::MergeLock,
        Reason::OwnLimit,
        Reason::NoModel,
        Reason::DispatchStopped,
        Reason::Pass,
        Reason::Tick,
    ];

    /// The word stored and shown.
    pub fn name(self) -> &'static str {
        match self {
            Reason::LaneCap => "lane_cap",
            Reason::Outranked => "outranked",
            Reason::RepoLanes => "repo_lanes",
            Reason::OpenPrs => "open_prs",
            Reason::StartedLimit => "started_limit",
            Reason::JobCap => "job_cap",
            Reason::BuildSlot => "build_slot",
            Reason::Memory => "memory",
            Reason::Disk => "disk",
            Reason::Cpu => "cpu",
            Reason::Host => "host",
            Reason::HostWaking => "host_waking",
            Reason::HostSpend => "host_spend",
            Reason::NoTools => "no_tools",
            Reason::Paused => "paused",
            Reason::Sweep => "sweep",
            Reason::Spend => "spend",
            Reason::Backoff => "backoff",
            Reason::Ci => "ci",
            Reason::CiQueued => "ci_queued",
            Reason::Github => "github",
            Reason::MainRed => "main_red",
            Reason::Merge => "merge",
            Reason::MergeLock => "merge_lock",
            Reason::OwnLimit => "own_limit",
            Reason::NoModel => "no_model",
            Reason::DispatchStopped => "dispatch_stopped",
            Reason::Pass => "pass",
            Reason::Tick => "tick",
        }
    }
}

impl std::fmt::Display for Reason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// What a ticket waits on now: the row it should have open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Waiting {
    pub reason: Reason,
    /// The host in question; `None` when none is.
    pub host: Option<String>,
    /// A fixed word or words the reason gives; never a measurement.
    pub cause: Option<String>,
    /// The text `yardd` gives for the refusal; figures go here.
    pub detail: Option<String>,
    /// Whether the ticket counts against its host's lane cap.
    pub holds_lane: bool,
}

impl Waiting {
    pub fn new(reason: Reason) -> Waiting {
        Waiting {
            reason,
            host: None,
            cause: None,
            detail: None,
            holds_lane: false,
        }
    }

    pub fn on(mut self, host: impl Into<String>) -> Waiting {
        self.host = Some(host.into());
        self
    }

    pub fn cause(mut self, cause: impl Into<String>) -> Waiting {
        self.cause = Some(cause.into());
        self
    }

    pub fn detail(mut self, detail: impl Into<String>) -> Waiting {
        self.detail = Some(detail.into());
        self
    }

    pub fn holding(mut self, holds_lane: bool) -> Waiting {
        self.holds_lane = holds_lane;
        self
    }

    /// Whether `open` is this same stretch: the same reason, host, cause and
    /// lane. The detail is not compared: free memory changing is no new
    /// stretch.
    fn same(&self, open: &OpenWait) -> bool {
        self.reason.name() == open.reason
            && self.host == open.host
            && self.cause == open.cause
            && self.holds_lane == open.holds_lane
    }
}

/// A gap longer than this in which `yardd` ran nothing is an outage. Exactly
/// this long is not one.
pub const OUTAGE_GAP_MS: i64 = 60 * 60 * 1000;

/// How long after `yardd` came back an outage is shown.
const OUTAGE_SHOWN_MS: i64 = 24 * 60 * 60 * 1000;

/// The last outage of `yardd` ([`Store::outage`]): from its last sight to the
/// first sight after it, both in the store's time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Outage {
    pub from: Timestamp,
    pub to: Timestamp,
}

impl Outage {
    /// The line `yard status` and `/pause` show, in the console's zone
    /// (contracts.md, "give an instant in the zone of `[console] time_zone`").
    pub fn text(&self) -> String {
        format!(
            "Nothing ran from {} to {}.",
            crate::store::shown_at(self.from),
            crate::store::shown_at(self.to)
        )
    }
}

/// The newest run of `yardd`, as [`Store::yardd_run_now`] reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct YarddRun {
    /// The binary's version; `None` for a run recorded before versions were.
    pub version: Option<String>,
    pub started_at: Timestamp,
    /// When the earliest run with this version started.
    pub deployed_at: Timestamp,
}

/// A ticket's open row of `ticket_waits`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenWait {
    pub ticket: TicketId,
    pub reason: String,
    pub host: Option<String>,
    pub cause: Option<String>,
    pub detail: Option<String>,
    pub holds_lane: bool,
    pub since: Timestamp,
}

impl OpenWait {
    /// `waiting` of `yard ticket show --json` and `GET /api/tickets/<id>`:
    /// `{reason, host, cause, detail, since}`, `since` in ms.
    pub fn json(&self) -> serde_json::Value {
        serde_json::json!({
            "reason": self.reason,
            "host": self.host,
            "cause": self.cause,
            "detail": self.detail,
            "since": self.since.0,
        })
    }

    /// [`Self::json`] with the host as people see it, for the console.
    pub fn shown_json(&self) -> serde_json::Value {
        let mut value = self.json();
        value["host"] = serde_json::json!(
            self.host
                .as_deref()
                .map(crate::values::host_names::shown_host)
        );
        value
    }

    /// `waiting: <reason> on <host> since <time>`, with no host part when
    /// it names none.
    pub fn line(&self) -> String {
        let on = self.host.as_ref().map_or(String::new(), |host| {
            format!(" on {}", crate::values::host_names::shown_host(host))
        });
        format!(
            "waiting: {}{on} since {}",
            self.reason,
            super::shown_at(self.since)
        )
    }
}

/// A row of `ticket_waits`, open or closed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaitRow {
    pub ticket: TicketId,
    pub reason: String,
    pub host: Option<String>,
    pub cause: Option<String>,
    pub holds_lane: bool,
    pub started_at: Timestamp,
    pub ended_at: Option<Timestamp>,
}

/// One reason and host's line of `held[]` (worker.md section 6b, D-342-1).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct HeldStat {
    pub reason: String,
    pub host: Option<String>,
    /// Distinct tickets held.
    pub tickets: u32,
    /// Seconds of the window, each stretch clipped to it.
    pub total_secs: i64,
    pub median_secs: i64,
    pub p90_secs: i64,
    /// The most tickets waiting on it at once.
    pub peak_tickets: u32,
    /// The part of `total_secs` spent by tickets that held a lane.
    pub lane_secs: i64,
}

/// `held[]` over a window, with what was not recorded in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldReport {
    pub held: Vec<HeldStat>,
    /// The window's time not recorded by any run of `yardd`.
    pub unseen_secs: i64,
    /// Where the record starts for this window: the latest of the window's
    /// start, when recording began and the daily delete's cut.
    pub held_from: Timestamp,
}

const COLUMNS: &str = "ticket, reason, host, cause, detail, holds_lane, started_at";

fn open_from(row: &rusqlite::Row<'_>) -> rusqlite::Result<OpenWait> {
    Ok(OpenWait {
        ticket: TicketId(row.get(0)?),
        reason: row.get(1)?,
        host: row.get(2)?,
        cause: row.get(3)?,
        detail: row.get(4)?,
        holds_lane: row.get(5)?,
        since: Timestamp(row.get(6)?),
    })
}

impl Store {
    /// Whether the newest run of `yardd` has ticked: rows of `ticket_waits`
    /// are written only then, so every row lies in a run's recorded time.
    fn run_ticked(&self) -> Result<bool, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT first_tick_at IS NOT NULL FROM yardd_runs ORDER BY id DESC LIMIT 1",
                [],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(false))
    }

    /// The newest run was seen now: its recorded time reaches now. A gap
    /// since its last sight is kept first, before that sight is written, but
    /// only once the run has ticked: a run's first tick is what ends a start's
    /// gap, so a run that never ticks keeps none.
    fn seen_now(&self) -> Result<(), StoreError> {
        self.joined(|| {
            let now = self.now().0;
            if self.run_ticked()? {
                self.keep_outage(now)?;
            }
            self.conn.execute(
                "UPDATE yardd_runs SET last_seen_at = MAX(last_seen_at, ?1)
                 WHERE id = (SELECT MAX(id) FROM yardd_runs)",
                [now],
            )?;
            Ok(())
        })
    }

    /// Keep the gap that a sight at `now` ends, if it is longer than
    /// [`OUTAGE_GAP_MS`] (identities.md section 3, "Sleep and restarts"). A
    /// run that has ticked measures from its own last sight, which is a wake.
    /// The first tick of a run measures from the last sight of an earlier run
    /// that ticked, which is a start: a run that never ticked counts for
    /// nothing, so a crash loop hides no gap. A clock set back is no gap.
    fn keep_outage(&self, now: i64) -> Result<(), StoreError> {
        let newest: Option<(Option<i64>, i64)> = self
            .conn
            .query_row(
                "SELECT first_tick_at, last_seen_at FROM yardd_runs ORDER BY id DESC LIMIT 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let since = match newest {
            None => None,
            Some((Some(_), last_seen)) => Some(last_seen),
            Some((None, _)) => self.conn.query_row(
                "SELECT MAX(last_seen_at) FROM yardd_runs WHERE first_tick_at IS NOT NULL",
                [],
                |row| row.get(0),
            )?,
        };
        if let Some(from) = since.filter(|from| now - from > OUTAGE_GAP_MS) {
            self.conn.execute(
                "INSERT INTO yardd_outage (id, from_ms, to_ms) VALUES (1, ?1, ?2)
                 ON CONFLICT (id) DO UPDATE SET from_ms = excluded.from_ms, to_ms = excluded.to_ms",
                params![from, now],
            )?;
        }
        Ok(())
    }

    /// The last gap that yardd ran nothing through, if it is still shown: it
    /// is shown until 24 hours after yardd came back (`to`).
    pub fn outage(&self) -> Result<Option<Outage>, StoreError> {
        let now = self.now().0;
        Ok(self
            .conn
            .query_row(
                "SELECT from_ms, to_ms FROM yardd_outage WHERE to_ms + ?1 > ?2",
                params![OUTAGE_SHOWN_MS, now],
                |row| {
                    Ok(Outage {
                        from: Timestamp(row.get(0)?),
                        to: Timestamp(row.get(1)?),
                    })
                },
            )
            .optional()?)
    }

    /// Start a run of `yardd` running `version`: end every open row at the
    /// last run's `last_seen_at`, never before the row started, and write
    /// the new run's row with its version, open again each row of a ticket
    /// waiting on GitHub's checks or at merge without a lane (worker.md section 6a), and fire the commitments a new
    /// run fires (`deploy:done`, `live:`), in one transaction.
    pub fn start_yardd_run_of(&self, version: &str) -> Result<(), StoreError> {
        self.start_yardd_run_with_history(version, None)
    }

    /// Start with the service's already-read git history. A missing history in
    /// the supplied value means the build could not be placed on main.
    pub fn start_yardd_run_with_history(
        &self,
        version: &str,
        history: Option<(&str, Option<&[String]>)>,
    ) -> Result<(), StoreError> {
        let history = history.map(|(repo, commits)| {
            serde_json::json!({"repo": repo, "commits": commits}).to_string()
        });
        self.seen_running.borrow_mut().clear();
        self.joined(|| {
            self.resume_activations()?;
            let last: Option<(i64, Option<String>)> = self
                .conn
                .query_row(
                    "SELECT last_seen_at, version FROM yardd_runs ORDER BY id DESC LIMIT 1",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let last_version = last.as_ref().map(|(_, version)| version.clone());
            // Read before every row ends. A row that gave its ticket's lane
            // up is the only record of it, so it opens again in this run.
            let released: Vec<i64> = self
                .conn
                .prepare(
                    "SELECT id FROM ticket_waits WHERE ended_at IS NULL
                     AND holds_lane = 0 AND (reason IN (?1, ?2) OR (reason = ?3
                         AND cause IN ('merge_hold', 'overlap', 'hold_over')))
                     ORDER BY id",
                )?
                .query_map(
                    [
                        Reason::Ci.name(),
                        Reason::CiQueued.name(),
                        Reason::Merge.name(),
                    ],
                    |row| row.get(0),
                )?
                .collect::<Result<_, _>>()?;
            if let Some((last, _)) = last {
                self.conn.execute(
                    "UPDATE ticket_waits SET ended_at = MAX(started_at, ?1) WHERE ended_at IS NULL",
                    [last],
                )?;
                // A worker still marked connected went when the last run
                // did: its connection could not outlive yardd.
                self.conn.execute(
                    "UPDATE host_workers SET down_at = ?1 WHERE down_at IS NULL",
                    [last],
                )?;
            }
            // No pass of the last run is left, so no merge call is under way.
            self.conn.execute("DELETE FROM merge_attempts", [])?;
            let now = self.now().0;
            self.conn.execute(
                "INSERT INTO yardd_runs (started_at, last_seen_at, version, live_history) VALUES (?1, ?1, ?2, ?3)",
                params![now, version, history],
            )?;
            for id in released {
                self.conn.execute(
                    "INSERT INTO ticket_waits
                         (ticket, reason, host, cause, detail, holds_lane, started_at)
                     SELECT ticket, reason, host, cause, detail, holds_lane, ?2
                     FROM ticket_waits WHERE id = ?1",
                    params![id, now],
                )?;
            }
            self.fire_on_yardd_run(last_version, version)
        })
    }

    /// Note that this run saw activation `id` still running.
    pub fn note_seen_running(&self, id: i64) {
        self.seen_running.borrow_mut().insert(id);
    }

    /// Whether this run saw activation `id` still running.
    pub fn was_seen_running(&self, id: i64) -> bool {
        self.seen_running.borrow().contains(&id)
    }

    /// The newest run of `yardd`: its version, when it started (`up_since`
    /// on `GET /api/system`), and when the earliest run with that version
    /// started (`deployed.at`; console-api.md Amendment 23, D-489-1). `None`
    /// before any run. A run recorded before versions were has none, and
    /// is then its own deploy.
    pub fn yardd_run_now(&self) -> Result<Option<YarddRun>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT r.version, r.started_at,
                        coalesce((SELECT MIN(e.started_at) FROM yardd_runs e
                                  WHERE e.version = r.version), r.started_at)
                 FROM yardd_runs r ORDER BY r.id DESC LIMIT 1",
                [],
                |row| {
                    Ok(YarddRun {
                        version: row.get(0)?,
                        started_at: Timestamp(row.get(1)?),
                        deployed_at: Timestamp(row.get(2)?),
                    })
                },
            )
            .optional()?)
    }

    /// A tick of the newest run: its first sets `first_tick_at`, and each
    /// moves `last_seen_at` to now. A row the start of the run opened again
    /// begins at the first tick, so every row lies in a run's recorded time.
    pub fn yardd_ticked(&self) -> Result<(), StoreError> {
        self.joined(|| {
            let now = self.now().0;
            self.keep_outage(now)?;
            if !self.run_ticked()? {
                self.conn.execute(
                    "UPDATE ticket_waits SET started_at = ?1 WHERE ended_at IS NULL",
                    [now],
                )?;
            }
            self.conn.execute(
                "UPDATE yardd_runs SET first_tick_at = COALESCE(first_tick_at, ?1),
                     last_seen_at = MAX(last_seen_at, ?1)
                 WHERE id = (SELECT MAX(id) FROM yardd_runs)",
                [now],
            )?;
            Ok(())
        })
    }

    /// The open row of `ticket`, if any.
    pub fn open_wait(&self, ticket: TicketId) -> Result<Option<OpenWait>, StoreError> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT {COLUMNS} FROM ticket_waits WHERE ticket = ?1 AND ended_at IS NULL"
                ),
                [ticket.0],
                open_from,
            )
            .optional()?)
    }

    /// What `ticket` is shown to wait on: its open row, but `tick` for a
    /// `paused` row once neither the global pause nor its repo's holds. The
    /// row itself changes at the next launch scan, which may be long in
    /// coming (D-1694-1). `since` stays the row's: it has waited that long.
    pub fn shown_wait(&self, ticket: TicketId) -> Result<Option<OpenWait>, StoreError> {
        let open = self.open_wait(ticket)?;
        open.map(|open| self.past_pause(open)).transpose()
    }

    /// [`Store::shown_wait`] of every ticket with an open row, by ticket.
    pub fn shown_waits(&self) -> Result<Vec<OpenWait>, StoreError> {
        let open = self.open_waits()?.into_iter();
        open.map(|open| self.past_pause(open)).collect()
    }

    /// `open` as [`Store::shown_wait`] shows it.
    fn past_pause(&self, open: OpenWait) -> Result<OpenWait, StoreError> {
        if open.reason != Reason::Paused.name()
            || self.pause()?.is_some()
            || self
                .repo_pauses()?
                .contains_key(&self.ticket(open.ticket)?.repo)
        {
            return Ok(open);
        }
        Ok(OpenWait {
            reason: Reason::Tick.name().to_string(),
            cause: None,
            detail: None,
            ..open
        })
    }

    /// Every open row, by ticket.
    pub fn open_waits(&self) -> Result<Vec<OpenWait>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM ticket_waits WHERE ended_at IS NULL ORDER BY ticket"
        ))?;
        Ok(statement
            .query_map([], open_from)?
            .collect::<Result<_, _>>()?)
    }

    /// Every row of `ticket`, oldest first.
    pub fn wait_rows(&self, ticket: TicketId) -> Result<Vec<WaitRow>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT ticket, reason, host, cause, holds_lane, started_at, ended_at
             FROM ticket_waits WHERE ticket = ?1 ORDER BY id",
        )?;
        Ok(statement
            .query_map([ticket.0], |row| {
                Ok(WaitRow {
                    ticket: TicketId(row.get(0)?),
                    reason: row.get(1)?,
                    host: row.get(2)?,
                    cause: row.get(3)?,
                    holds_lane: row.get(4)?,
                    started_at: Timestamp(row.get(5)?),
                    ended_at: row.get::<_, Option<i64>>(6)?.map(Timestamp),
                })
            })?
            .collect::<Result<_, _>>()?)
    }

    /// Make `waiting` the open row of `ticket`: when its open row is the same
    /// stretch nothing is written; otherwise the open row ends now and a new
    /// one opens, in one transaction. An open row that began now has no
    /// length, and the new reason takes its place. Nothing is written before
    /// the newest run of `yardd` has ticked. Returns whether a row was
    /// written.
    pub fn wait_set(&self, ticket: TicketId, waiting: &Waiting) -> Result<bool, StoreError> {
        self.joined(|| {
            if !self.run_ticked()? {
                return Ok(false);
            }
            let open = self.open_wait(ticket)?;
            if open.as_ref().is_some_and(|open| waiting.same(open)) {
                return Ok(false);
            }
            match open {
                Some(open) if open.since == self.now() => {
                    self.conn.execute(
                        "DELETE FROM ticket_waits WHERE ticket = ?1 AND ended_at IS NULL",
                        [ticket.0],
                    )?;
                }
                _ => {
                    self.end_open_wait(ticket)?;
                }
            }
            self.conn.execute(
                "INSERT INTO ticket_waits
                     (ticket, reason, host, cause, detail, holds_lane, started_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    ticket.0,
                    waiting.reason.name(),
                    waiting.host,
                    waiting.cause,
                    waiting.detail,
                    waiting.holds_lane,
                    self.now().0
                ],
            )?;
            self.seen_now()?;
            Ok(true)
        })
    }

    /// Set the `detail` of `ticket`'s open row in place: the stretch goes
    /// on, and only what it says changes. Returns whether it had a row.
    pub fn wait_detail(&self, ticket: TicketId, detail: &str) -> Result<bool, StoreError> {
        let set = self.conn.execute(
            "UPDATE ticket_waits SET detail = ?2 WHERE ticket = ?1 AND ended_at IS NULL",
            params![ticket.0, detail],
        )?;
        Ok(set > 0)
    }

    /// End `ticket`'s open row now, if it has one. Returns whether it had.
    pub fn wait_end(&self, ticket: TicketId) -> Result<bool, StoreError> {
        self.joined(|| self.end_open_wait(ticket))
    }

    /// The writes of [`Store::wait_end`], for a caller's transaction: a park,
    /// a hold, a blocker or a close ends the row in the transaction that
    /// writes it.
    pub(super) fn end_open_wait(&self, ticket: TicketId) -> Result<bool, StoreError> {
        let ended = self.conn.execute(
            "UPDATE ticket_waits SET ended_at = MAX(started_at, ?2)
             WHERE ticket = ?1 AND ended_at IS NULL",
            params![ticket.0, self.now().0],
        )?;
        if ended > 0 {
            self.seen_now()?;
        }
        Ok(ended > 0)
    }

    /// The daily delete: closed rows that ended before `before` go, and the
    /// cut moves forward to `before`, never back. Returns the rows deleted.
    pub fn prune_waits(&self, before: Timestamp) -> Result<usize, StoreError> {
        self.joined(|| {
            let deleted = self.conn.execute(
                "DELETE FROM ticket_waits WHERE ended_at IS NOT NULL AND ended_at < ?1",
                [before.0],
            )?;
            self.conn.execute(
                "INSERT INTO ticket_waits_cut (id, cut_at) VALUES (1, ?1)
                 ON CONFLICT (id) DO UPDATE SET cut_at = MAX(cut_at, excluded.cut_at)",
                [before.0],
            )?;
            Ok(deleted)
        })
    }

    /// `held[]` of `GET /api/rounds` over the window from `since` to now
    /// (worker.md section 6b, D-342-1): per reason and host, every stretch
    /// clipped to the window from `held_from`, an open one counted to now.
    /// Largest total first. `unseen_secs` is the window less the time the
    /// runs of `yardd` recorded: each from its first tick to its last sight,
    /// the newest to now; a run that never ticked recorded nothing.
    pub fn held_report(&self, since: Timestamp) -> Result<HeldReport, StoreError> {
        let now = self.now().0;
        let began: Option<i64> =
            self.conn
                .query_row("SELECT MIN(started_at) FROM yardd_runs", [], |row| {
                    row.get(0)
                })?;
        let cut: i64 = self
            .conn
            .query_row("SELECT cut_at FROM ticket_waits_cut", [], |row| row.get(0))
            .optional()?
            .unwrap_or(i64::MIN);
        let from = since.0.max(began.unwrap_or(i64::MIN)).max(cut).min(now);
        let mut statement = self.conn.prepare(
            "SELECT ticket, reason, host, holds_lane, started_at, ended_at FROM ticket_waits
             WHERE (ended_at IS NULL AND ?2) OR ended_at > ?1 ORDER BY id",
        )?;
        type Row = (i64, String, Option<String>, bool, i64, Option<i64>);
        // Before the newest run ticks, its open rows are those it opened
        // again at its start: that time is recorded by no run.
        let rows: Vec<Row> = statement
            .query_map(params![from, self.run_ticked()?], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            })?
            .collect::<Result<_, _>>()?;
        #[derive(Default)]
        struct Group {
            tickets: BTreeSet<i64>,
            lengths: Vec<i64>,
            lane_ms: i64,
            spans: Vec<(i64, i64)>,
        }
        let mut groups: BTreeMap<(String, Option<String>), Group> = BTreeMap::new();
        for (ticket, reason, host, holds_lane, started, ended) in rows {
            let start = started.max(from);
            let end = ended.unwrap_or(now).min(now);
            if end <= start {
                continue;
            }
            let group = groups.entry((reason, host)).or_default();
            group.tickets.insert(ticket);
            group.lengths.push(end - start);
            if holds_lane {
                group.lane_ms += end - start;
            }
            group.spans.push((start, end));
        }
        let mut held: Vec<HeldStat> = groups
            .into_iter()
            .map(|((reason, host), mut group)| {
                group.lengths.sort_unstable();
                let mut edges: Vec<(i64, i32)> = group
                    .spans
                    .iter()
                    .flat_map(|(start, end)| [(*start, 1), (*end, -1)])
                    .collect();
                // An end before a start at the same time: two stretches that
                // meet are not at once.
                edges.sort_unstable();
                let (mut at_once, mut peak) = (0i32, 0i32);
                for (_, step) in edges {
                    at_once += step;
                    peak = peak.max(at_once);
                }
                HeldStat {
                    reason,
                    host,
                    tickets: group.tickets.len() as u32,
                    total_secs: group.lengths.iter().sum::<i64>() / 1000,
                    median_secs: nearest_rank(&group.lengths, 50) / 1000,
                    p90_secs: nearest_rank(&group.lengths, 90) / 1000,
                    peak_tickets: peak.max(0) as u32,
                    lane_secs: group.lane_ms / 1000,
                }
            })
            .collect();
        held.sort_by(|a, b| {
            b.total_secs
                .cmp(&a.total_secs)
                .then_with(|| a.reason.cmp(&b.reason))
                .then_with(|| a.host.cmp(&b.host))
        });
        let mut statement = self.conn.prepare(
            "SELECT first_tick_at, last_seen_at, id = (SELECT MAX(id) FROM yardd_runs)
             FROM yardd_runs WHERE first_tick_at IS NOT NULL ORDER BY first_tick_at",
        )?;
        let runs: Vec<(i64, i64, bool)> = statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
            .collect::<Result<_, _>>()?;
        let mut recorded = 0i64;
        let mut reached = from;
        for (first_tick, last_seen, newest) in runs {
            let end = match newest {
                true => now,
                false => last_seen.min(now),
            };
            let start = first_tick.max(reached);
            if end > start {
                recorded += end - start;
                reached = end;
            }
        }
        Ok(HeldReport {
            held,
            unseen_secs: (now - from - recorded).max(0) / 1000,
            held_from: Timestamp(from),
        })
    }
}

#[cfg(test)]
mod tests;
