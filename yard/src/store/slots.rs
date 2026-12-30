//! Slots: how many lanes and how many builds a host may run at once.
//!
//! Edit it for: Slot accounting.

use std::collections::BTreeMap;

use rusqlite::{OptionalExtension, params};
use serde::Serialize;

use super::{Store, StoreError};
use crate::values::ids::TicketId;

/// A host's caps. Builds and checks have their own cap, apart from lanes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Caps {
    pub lanes: u32,
    pub builds: u32,
}

/// A build slot a host holds, as kept for a restart (repos.md section 3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlotHold {
    pub key: String,
    pub host: String,
    pub ticket: Option<i64>,
    pub repo: String,
    pub slot: u32,
    pub builds: Option<u32>,
    pub mem_mb: u64,
    pub disk_gb: u64,
    /// When the guard has killed the command at the latest, in ms since the
    /// epoch; `None` for a check.
    pub until_ms: Option<i64>,
    /// When the hold is given back if its guard has not claimed it, in ms
    /// since the epoch; `None` once claimed, and for a check.
    pub claim_by_ms: Option<i64>,
    /// The process id of the guard that claimed the hold.
    pub guard_pid: Option<i64>,
    /// When its build started, in ms since the epoch: a check's as its slot
    /// was taken, a `yard slot run`'s at its guard's latest claim; `None`
    /// before a claim. Read only: keeping a hold sets it.
    pub started_ms: Option<i64>,
}

impl SlotHold {
    /// The job whose `yard slot run` holds it: its key without the tag.
    pub(crate) fn job(&self) -> &str {
        self.key
            .split_once(".slot.")
            .map_or(self.key.as_str(), |(job, _)| job)
    }
}

/// A ticket's timeout and consecutive waits, across steps and heads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlotWait {
    pub job: String,
    pub cause: String,
    pub count: u32,
    pub since_ms: Option<i64>,
}

impl Store {
    /// The most recently applied build cap, including a worker's ceiling.
    /// Unlike `caps`, this is the effective cap, not an operator's request.
    pub(crate) fn effective_build_cap(&self, host: &str) -> Result<Option<u32>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT cap FROM build_caps WHERE host = ?1 ORDER BY id DESC LIMIT 1",
                [host],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// The last timeout, including history retained until a slot is claimed.
    pub fn slot_wait(
        &self,
        ticket: crate::values::ids::TicketId,
    ) -> Result<Option<SlotWait>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT job, cause, count, since_ms FROM slot_waits WHERE ticket = ?1",
                [ticket.0],
                |row| {
                    Ok(SlotWait {
                        job: row.get(0)?,
                        cause: row.get(1)?,
                        count: row.get(2)?,
                        since_ms: row.get(3)?,
                    })
                },
            )
            .optional()?)
    }

    /// The tickets in an active build-slot wait.
    pub fn active_slot_waits(&self) -> Result<Vec<TicketId>, StoreError> {
        let mut statement = self
            .conn
            .prepare("SELECT ticket FROM slot_waits WHERE since_ms IS NOT NULL ORDER BY ticket")?;
        let tickets = statement.query_map([], |row| row.get(0).map(TicketId))?;
        Ok(tickets.collect::<Result<_, _>>()?)
    }

    /// Commit the wait, job end and saved work in one claim-fenced write.
    /// Restoring waits leave the consecutive capacity-wait count unchanged.
    /// The waiting row also recovers a pass lost before it reports a park.
    pub(crate) fn begin_slot_wait(&self, held: super::Held<'_>) -> Result<(), StoreError> {
        self.while_held(held, || {
            self.conn.execute(
                "UPDATE slot_waits SET count = count + CASE WHEN cause = 'restoring' THEN 0 ELSE 1 END, since_ms = ?2 WHERE ticket = ?1",
                params![held.ticket.0, self.now().0],
            )?;
            Ok(())
        })
    }

    /// Clear only the wait's start: only a claimed slot resets its count.
    pub(crate) fn resume_slot_wait(&self, held: super::Held<'_>) -> Result<(), StoreError> {
        self.while_held(held, || {
            self.conn.execute(
                "UPDATE slot_waits SET since_ms = NULL WHERE ticket = ?1",
                [held.ticket.0],
            )?;
            Ok(())
        })
    }

    /// Record the last slot-run timeout without resetting this ticket's
    /// consecutive wait count, which spans jobs and heads.
    pub fn record_slot_wait(
        &self,
        ticket: crate::values::ids::TicketId,
        job: &str,
        cause: &str,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO slot_waits (ticket, job, cause) VALUES (?1, ?2, ?3)
             ON CONFLICT(ticket) DO UPDATE SET job = excluded.job, cause = excluded.cause",
            params![ticket.0, job, cause],
        )?;
        Ok(())
    }

    /// Those of `keys` that name a job that has ended, each with its job's
    /// ticket. A key that names no job is not among them.
    pub(crate) fn ended_jobs(
        &self,
        keys: &[String],
    ) -> Result<Vec<(String, Option<TicketId>)>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT runs.ticket_id FROM jobs LEFT JOIN runs ON runs.id = jobs.run_id
             WHERE jobs.key = ?1 AND jobs.state IS NOT NULL",
        )?;
        let mut ended = Vec::new();
        for key in keys {
            let ticket: Option<Option<i64>> =
                statement.query_row([key], |row| row.get(0)).optional()?;
            if let Some(ticket) = ticket {
                ended.push((key.clone(), ticket.map(TicketId)));
            }
        }
        Ok(ended)
    }

    /// Keep a hold, as the slot is taken. A key already kept stays as it was.
    pub fn keep_slot_hold(&self, hold: &SlotHold) -> Result<(), StoreError> {
        let kept = self.conn.execute(
            "INSERT OR IGNORE INTO slot_holds
                 (key, host, ticket, repo, slot, builds, mem_mb, disk_gb, until_ms, claim_by_ms,
                  guard_pid, started_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11,
                     CASE WHEN ?10 IS NULL THEN ?12 END)",
            params![
                hold.key,
                hold.host,
                hold.ticket,
                hold.repo,
                hold.slot,
                hold.builds,
                i64::try_from(hold.mem_mb).unwrap_or(i64::MAX),
                i64::try_from(hold.disk_gb).unwrap_or(i64::MAX),
                hold.until_ms,
                hold.claim_by_ms,
                hold.guard_pid,
                self.now().0
            ],
        )?;
        self.note_start(&hold.host, kept > 0 && hold.claim_by_ms.is_none())?;
        if kept > 0 {
            self.note_build(hold)?;
        }
        Ok(())
    }

    /// Keep `host`'s latest build start at now, when `started`.
    fn note_start(&self, host: &str, started: bool) -> Result<(), StoreError> {
        if started {
            self.conn.execute(
                "INSERT INTO host_build_starts (host, started_ms) VALUES (?1, ?2)
                 ON CONFLICT (host) DO UPDATE SET started_ms = MAX(started_ms, ?2)",
                params![host, self.now().0],
            )?;
        }
        Ok(())
    }

    /// Record that a hold's guard claimed it, running as `pid`: its build
    /// started now, as each later claim (the command's group) restarts it.
    pub fn claim_slot_hold(&self, key: &str, pid: Option<i64>) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE slot_holds SET claim_by_ms = NULL, guard_pid = ?2,
                    started_ms = ?3
             WHERE key = ?1",
            params![key, pid, self.now().0],
        )?;
        self.note_build_claimed(key)?;
        let host: Option<String> = self
            .conn
            .query_row("SELECT host FROM slot_holds WHERE key = ?1", [key], |row| {
                row.get(0)
            })
            .optional()?;
        if let Some(host) = host {
            self.note_start(&host, true)?;
        }
        Ok(())
    }

    /// When the latest build on `host` started, in ms on the store's clock,
    /// whether or not it still holds its slot: a build a check began when its
    /// slot was taken, and a `yard slot run` when its guard claimed the slot.
    /// `None` when none has. A restart reads it so the next start waits as it
    /// would have (repos.md, Amendment 2026-12-12).
    pub(crate) fn latest_slot_start(&self, host: &str) -> Result<Option<i64>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT started_ms FROM host_build_starts WHERE host = ?1",
                [host],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Give an unclaimed hold a new deadline, `claim_by_ms`: its guard runs
    /// and has not claimed it yet.
    pub(crate) fn renew_slot_claim(&self, key: &str, claim_by_ms: i64) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE slot_holds SET claim_by_ms = ?2 WHERE key = ?1 AND claim_by_ms IS NOT NULL",
            params![key, claim_by_ms],
        )?;
        Ok(())
    }

    /// Move a hold's end to `until_ms`.
    #[cfg(test)]
    pub(crate) fn extend_slot_hold(&self, key: &str, until_ms: i64) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE slot_holds SET until_ms = ?2 WHERE key = ?1",
            params![key, until_ms],
        )?;
        Ok(())
    }

    /// Drop a hold, as the slot is freed.
    pub fn drop_slot_hold(&self, key: &str) -> Result<(), StoreError> {
        self.conn
            .execute("DELETE FROM slot_holds WHERE key = ?1", [key])?;
        self.note_build_freed(key)?;
        Ok(())
    }

    /// Drop `hold`, freed at its deadline (repos.md, The command), and record
    /// `slot.expired` on its ticket. `survivors` are the pids of its command's
    /// group still alive, `None` when the host cannot be asked from here;
    /// `set_aside` is where its build directory went. Any survivor, or none
    /// known, raises an alert to the first role of `[alerts] host` naming
    /// the host and the pids.
    pub(crate) fn slot_expired(
        &self,
        hold: &SlotHold,
        survivors: Option<&[i64]>,
        set_aside: Option<&str>,
    ) -> Result<(), StoreError> {
        // One transaction: a failure after the drop would lose the event or
        // the alert, and the hold, which the next tick retries from, with it.
        self.joined(|| self.record_slot_expired(hold, survivors, set_aside))
    }

    fn record_slot_expired(
        &self,
        hold: &SlotHold,
        survivors: Option<&[i64]>,
        set_aside: Option<&str>,
    ) -> Result<(), StoreError> {
        let job = hold.job();
        self.drop_slot_hold(&hold.key)?;
        if let Some(ticket) = hold.ticket {
            self.append_event(
                crate::values::ids::TicketId(ticket),
                "slot.expired",
                &serde_json::json!({
                    "host": hold.host, "repo": hold.repo, "slot": hold.slot, "job": job,
                    "key": hold.key, "survivors": survivors, "set_aside": set_aside,
                }),
            )?;
        }
        if survivors.is_some_and(<[i64]>::is_empty) {
            return Ok(());
        }
        let pids = match survivors {
            Some(pids) => pids
                .iter()
                .map(i64::to_string)
                .collect::<Vec<_>>()
                .join(", "),
            None => "unknown (its host could not be asked)".to_string(),
        };
        let aside = set_aside.map_or(String::new(), |path| {
            format!(" Its build directory was set aside at {path} and is removed once they exit.")
        });
        let body = format!(
            "Slot expired: slot {} of {} on {}, held by {job}, passed check_timeout_secs plus \
             the kill grace and was freed. Processes of its command still alive: {pids}.{aside}",
            hold.slot, hold.repo, hold.host
        );
        self.new_post(&super::NewPost {
            sender: super::YARDD.to_string(),
            addressee: Some(self.routing.alerts.host.first().to_string()),
            kind: super::PostKind::Alert,
            ticket: hold.ticket.map(crate::values::ids::TicketId),
            reply_to: None,
            body,
        })?;
        Ok(())
    }

    /// The holds kept for `host`, in the order they were taken.
    pub fn slot_holds(&self, host: &str) -> Result<Vec<SlotHold>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT key, host, ticket, repo, slot, builds, mem_mb, disk_gb, until_ms, claim_by_ms,
                    guard_pid, started_ms
             FROM slot_holds WHERE host = ?1 ORDER BY rowid",
        )?;
        let holds = statement
            .query_map([host], |row| {
                Ok(SlotHold {
                    key: row.get(0)?,
                    host: row.get(1)?,
                    ticket: row.get(2)?,
                    repo: row.get(3)?,
                    slot: row.get(4)?,
                    builds: row.get(5)?,
                    mem_mb: row.get::<_, i64>(6)?.try_into().unwrap_or(0),
                    disk_gb: row.get::<_, i64>(7)?.try_into().unwrap_or(0),
                    until_ms: row.get(8)?,
                    claim_by_ms: row.get(9)?,
                    guard_pid: row.get(10)?,
                    started_ms: row.get(11)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(holds)
    }

    pub fn set_caps(&self, host: &str, caps: Caps) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO slots (host, lane_cap, build_cap) VALUES (?1, ?2, ?3)
             ON CONFLICT (host) DO UPDATE SET lane_cap = ?2, build_cap = ?3",
            params![host, caps.lanes, caps.builds],
        )?;
        Ok(())
    }

    /// Set the job cap a role asked for on `host` (worker.md section 6a).
    /// It writes only the job cap: a host with no lane or build caps set by
    /// a role keeps its configured ones.
    pub fn set_job_cap(&self, host: &str, jobs: u32) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO job_caps (host, jobs) VALUES (?1, ?2)
             ON CONFLICT (host) DO UPDATE SET jobs = ?2",
            params![host, jobs],
        )?;
        Ok(())
    }

    /// Forget the lane and build caps a role set on `host`, so the config's
    /// hold.
    pub(super) fn clear_caps(&self, host: &str) -> Result<(), StoreError> {
        self.conn
            .execute("DELETE FROM slots WHERE host = ?1", [host])?;
        Ok(())
    }

    /// Forget the job cap a role set on `host`, so the config's holds.
    pub(super) fn clear_job_cap(&self, host: &str) -> Result<(), StoreError> {
        self.conn
            .execute("DELETE FROM job_caps WHERE host = ?1", [host])?;
        Ok(())
    }

    /// The job cap a role set on `host`, or `None` when none was.
    pub fn job_cap(&self, host: &str) -> Result<Option<u32>, StoreError> {
        Ok(self
            .conn
            .query_row("SELECT jobs FROM job_caps WHERE host = ?1", [host], |row| {
                row.get(0)
            })
            .optional()?)
    }

    /// Hold `lanes` of `host`'s lanes for `repo`, as a role asked with `yard
    /// caps --reserve` (repos.md section 5, "Lanes held for a repo"). It
    /// overrides the config's hold for that repo; 0 holds none.
    pub(crate) fn set_reserve(&self, host: &str, repo: &str, lanes: u32) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO lane_reserves (host, repo, lanes) VALUES (?1, ?2, ?3)
             ON CONFLICT (host, repo) DO UPDATE SET lanes = ?3",
            params![host, repo, lanes],
        )?;
        Ok(())
    }

    /// The lanes a role held on `host`, by repo: only the repos one was set
    /// for.
    pub(crate) fn reserves(&self, host: &str) -> Result<BTreeMap<String, u32>, StoreError> {
        let mut statement = self
            .conn
            .prepare("SELECT repo, lanes FROM lane_reserves WHERE host = ?1")?;
        let rows = statement
            .query_map([host], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?;
        Ok(rows)
    }

    /// A host's caps, or `None` when none were set.
    pub fn caps(&self, host: &str) -> Result<Option<Caps>, StoreError> {
        let caps = self
            .conn
            .query_row(
                "SELECT lane_cap, build_cap FROM slots WHERE host = ?1",
                [host],
                |row| {
                    Ok(Caps {
                        lanes: row.get(0)?,
                        builds: row.get(1)?,
                    })
                },
            )
            .optional()?;
        Ok(caps)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testing::store;

    #[test]
    fn slot_timeouts_replace_the_cause_without_resetting_the_ticket_count() {
        let (store, _) = store();
        let ticket = crate::store::testing::ticket(&store, "slots", &[]).id;
        store.record_slot_wait(ticket, "first", "full").unwrap();
        store
            .conn
            .execute(
                "UPDATE slot_waits SET count = 2, since_ms = 10 WHERE ticket = ?1",
                [ticket.0],
            )
            .unwrap();
        store.record_slot_wait(ticket, "next", "disk").unwrap();
        let row = store
            .conn
            .query_row(
                "SELECT job, cause, count, since_ms FROM slot_waits WHERE ticket = ?1",
                [ticket.0],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, Option<i64>>(3)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(row, ("next".into(), "disk".into(), 2, Some(10)));
    }

    #[test]
    fn claiming_a_job_slot_and_unparking_clear_timeout_history() {
        let (store, _) = store();
        let ticket = crate::store::testing::ticket(&store, "slots", &[]).id;
        store.record_slot_wait(ticket, "job", "full").unwrap();
        let hold = SlotHold {
            key: "job.slot.1".into(),
            host: "host".into(),
            ticket: Some(ticket.0),
            repo: "example/widgets".into(),
            slot: 1,
            builds: None,
            mem_mb: 0,
            disk_gb: 0,
            until_ms: None,
            claim_by_ms: Some(100),
            guard_pid: None,
            started_ms: None,
        };
        store.keep_slot_hold(&hold).unwrap();
        let count = || {
            store
                .conn
                .query_row("SELECT count(*) FROM slot_waits", [], |r| {
                    r.get::<_, i64>(0)
                })
                .unwrap()
        };
        assert_eq!(
            count(),
            1,
            "taking an unclaimed slot does not reset history"
        );
        store.claim_slot_hold(&hold.key, Some(1)).unwrap();
        assert_eq!(count(), 0);
        store.record_slot_wait(ticket, "next", "full").unwrap();
        store
            .append_event(ticket, "unparked", &serde_json::json!({"by": "owner"}))
            .unwrap();
        assert_eq!(count(), 0);
    }

    #[test]
    fn the_latest_start_outlives_the_hold_of_a_finished_build() {
        let (store, _) = store();
        assert_eq!(store.latest_slot_start("test-host").unwrap(), None);
        let hold = SlotHold {
            key: "k".to_string(),
            host: "test-host".to_string(),
            ticket: None,
            repo: "example/widgets".to_string(),
            slot: 1,
            builds: None,
            mem_mb: 0,
            disk_gb: 0,
            until_ms: Some(i64::MAX),
            claim_by_ms: None,
            guard_pid: None,
            started_ms: None,
        };
        store.keep_slot_hold(&hold).unwrap();
        let at = store.latest_slot_start("test-host").unwrap();
        assert!(at.is_some());
        store.drop_slot_hold("k").unwrap();
        assert_eq!(store.latest_slot_start("test-host").unwrap(), at);
        assert_eq!(store.latest_slot_start("other-host").unwrap(), None);
    }

    #[test]
    fn reserves_are_kept_per_host_and_repo_and_can_be_changed() {
        let (store, _) = store();
        assert!(store.reserves("test-host").unwrap().is_empty());
        store
            .set_reserve("test-host", "example/widgets", 2)
            .unwrap();
        store
            .set_reserve("other-host", "example/widgets", 1)
            .unwrap();
        store
            .set_reserve("test-host", "example/widgets", 0)
            .unwrap();
        let held = store.reserves("test-host").unwrap();
        assert_eq!(
            held.into_iter().collect::<Vec<_>>(),
            [("example/widgets".to_string(), 0)]
        );
        assert_eq!(store.reserves("other-host").unwrap()["example/widgets"], 1);
    }

    #[test]
    fn caps_are_kept_per_host_and_can_be_changed() {
        let (store, _) = store();
        assert_eq!(store.caps("test-host").unwrap(), None);

        store
            .set_caps(
                "test-host",
                Caps {
                    lanes: 4,
                    builds: 2,
                },
            )
            .unwrap();
        store
            .set_caps(
                "other-host",
                Caps {
                    lanes: 1,
                    builds: 1,
                },
            )
            .unwrap();
        store
            .set_caps(
                "test-host",
                Caps {
                    lanes: 6,
                    builds: 2,
                },
            )
            .unwrap();

        assert_eq!(
            store.caps("test-host").unwrap(),
            Some(Caps {
                lanes: 6,
                builds: 2
            })
        );
    }

    #[test]
    fn a_job_cap_is_kept_beside_the_lane_and_build_caps() {
        let (store, _) = store();
        let caps = Caps {
            lanes: 4,
            builds: 2,
        };
        assert_eq!(store.job_cap("test-host").unwrap(), None);
        store.set_job_cap("test-host", 2).unwrap();
        assert_eq!(store.job_cap("test-host").unwrap(), Some(2));
        // Setting the job cap sets no lane or build cap.
        assert_eq!(store.caps("test-host").unwrap(), None);
        // Setting the lanes keeps the job cap; setting the job cap keeps the
        // lanes.
        let raised = Caps {
            lanes: 6,
            builds: 2,
        };
        store.set_caps("test-host", raised).unwrap();
        assert_eq!(store.job_cap("test-host").unwrap(), Some(2));
        store.set_job_cap("test-host", 3).unwrap();
        assert_eq!(store.job_cap("test-host").unwrap(), Some(3));
        assert_eq!(store.caps("test-host").unwrap(), Some(raised));
        // A host with lanes set and no job cap has none.
        store.set_caps("other-host", caps).unwrap();
        assert_eq!(store.job_cap("other-host").unwrap(), None);
    }

    /// An expired hold is dropped with a `slot.expired` event naming its
    /// job, and an alert to the coordinator naming the host and the pids
    /// still alive (D-848-1); with none alive, no alert.
    #[test]
    fn an_expired_hold_records_its_job_and_alerts_with_the_survivors() {
        let (store, _) = store();
        let id = crate::store::testing::ticket(&store, "t", &[]).id;
        let hold = |tag: &str| SlotHold {
            key: format!("t-{}-build-1.slot.{tag}", id.0),
            host: "test-host".to_string(),
            ticket: Some(id.0),
            repo: "example/widgets".to_string(),
            slot: 1,
            builds: None,
            mem_mb: 0,
            disk_gb: 0,
            until_ms: Some(1),
            claim_by_ms: None,
            guard_pid: Some(77),
            started_ms: Some(1),
        };
        let (quiet, stuck) = (hold("quiet"), hold("stuck"));
        store.keep_slot_hold(&quiet).unwrap();
        store.keep_slot_hold(&stuck).unwrap();
        let before = store
            .posts_since(crate::values::ids::Timestamp(0))
            .unwrap()
            .len();

        store.slot_expired(&quiet, Some(&[]), None).unwrap();
        assert_eq!(
            store
                .posts_since(crate::values::ids::Timestamp(0))
                .unwrap()
                .len(),
            before
        );
        store
            .slot_expired(&stuck, Some(&[77, 78]), Some("/c/slot-1.expired-x-77"))
            .unwrap();

        assert!(store.slot_holds("test-host").unwrap().is_empty());
        let events: Vec<_> = store
            .events(id)
            .unwrap()
            .into_iter()
            .filter(|event| event.name == "slot.expired")
            .collect();
        assert_eq!(events.len(), 2);
        let last = &events[1].payload;
        assert_eq!(last["job"], format!("t-{}-build-1", id.0));
        assert_eq!(last["host"], "test-host");
        assert_eq!(last["survivors"], serde_json::json!([77, 78]));
        assert_eq!(last["set_aside"], "/c/slot-1.expired-x-77");
        let posts = store.posts_since(crate::values::ids::Timestamp(0)).unwrap();
        let alert = posts.last().unwrap();
        assert_eq!(alert.kind, crate::store::PostKind::Alert);
        // What passes the template's three lines is in the detail.
        let whole = format!(
            "{}\n{}",
            alert.body,
            alert.detail.as_deref().unwrap_or_default()
        );
        assert!(whole.contains("test-host"), "{whole}");
        assert!(whole.contains("77, 78"), "{whole}");
    }

    /// A failure after the drop rolls it back: the hold stays kept, so the
    /// next tick retries the event and the alert rather than losing them.
    #[test]
    fn an_expiry_that_cannot_be_recorded_keeps_the_hold() {
        let (store, _) = store();
        let hold = SlotHold {
            key: "t-99999-build-1.slot.x".to_string(),
            host: "test-host".to_string(),
            // No such ticket: the event's write fails.
            ticket: Some(99_999),
            repo: "example/widgets".to_string(),
            slot: 1,
            builds: None,
            mem_mb: 0,
            disk_gb: 0,
            until_ms: Some(1),
            claim_by_ms: None,
            guard_pid: Some(77),
            started_ms: Some(1),
        };
        store.keep_slot_hold(&hold).unwrap();
        assert!(store.slot_expired(&hold, Some(&[77]), None).is_err());
        assert_eq!(store.slot_holds("test-host").unwrap().len(), 1);
        assert!(
            store
                .posts_since(crate::values::ids::Timestamp(0))
                .unwrap()
                .is_empty()
        );
    }
}
