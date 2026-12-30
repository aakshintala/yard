//! Merge holds (`docs/design/move.md`, section 3, Merge holds): a ticket's
//! work goes on and its merge waits until the hold is cleared.
//!
//! Holds: the hold itself; `until.rs` has the trigger that clears one.
//!
//! Edit it for: what sets, clears or replaces a merge hold.

use rusqlite::{OptionalExtension, params};
use serde::Serialize;

use super::tickets::bad_why;
use super::{EventRow, Held, Store, StoreError, TicketState};
use crate::values::ids::{TicketId, Timestamp};

mod until;

/// The event that sets or clears a merge hold: `{by, set, why}`, `set` true to
/// set and false to clear, `why` null on a clear, and `until` the trigger that
/// clears the hold when it was set with one, or that fired when `by` is
/// `yardd`. `yard ticket
/// hold --merge-only` wrote it to `merge_holds` in the same transaction
/// (`docs/design/move.md`, section 3, Merge holds). Not a conductor event; like
/// `ticket.fixes_main`, it annotates the record and is never its last record. A
/// merge-held ticket at its merge waits with reason `merge` and cause
/// `merge_hold`.
pub(crate) const TICKET_MERGE_HOLD: &str = "ticket.merge_hold";

/// The ticket actions a [`TICKET_MERGE_HOLD`] event is noted as: the hold
/// and its release, which its name alone does not tell apart.
pub(super) const MERGE_HOLD_SET: &str = "merge hold set";
pub(super) const MERGE_HOLD_CLEARED: &str = "merge hold cleared";

/// The action a [`TICKET_MERGE_HOLD`] event with `payload` is noted as.
pub(super) fn hold_action(payload: &serde_json::Value) -> &'static str {
    match payload["set"].as_bool() {
        Some(false) => MERGE_HOLD_CLEARED,
        _ => MERGE_HOLD_SET,
    }
}

/// A ticket's merge hold: who set it, why, and when.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MergeHold {
    pub by: String,
    pub why: String,
    pub(crate) since: Timestamp,
}

/// Why [`Store::begin_merge`] began nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MergeStop {
    /// The ticket has a merge hold.
    Held(MergeHold),
    /// A role placed the ticket since the pass read its record: the pass
    /// reads it again.
    Placed,
}

impl Store {
    /// Copy a parent's hold into a newly filed slice in the caller's transaction.
    pub(super) fn copy_split_merge_hold(
        &self,
        parent: TicketId,
        slice: TicketId,
    ) -> Result<(), StoreError> {
        use super::Trigger;
        use super::park_until::When;

        let Some(hold) = self.merge_hold(parent)? else {
            return Ok(());
        };
        let until = self.merge_hold_until(parent)?.map(|(trigger, _)| trigger);
        let about_parent = if let Some(trigger) = &until {
            let when = When::parse(trigger)?;
            if when.ticket() == Some(parent) {
                true
            } else {
                match when {
                    When::Shared(Trigger::JobEnded(job)) => {
                        self.jobs(parent)?.iter().any(|row| row.id.0 == job)
                    }
                    When::Shared(Trigger::TopicClosed(id))
                    | When::Answered(id)
                    | When::Resolved(id) => {
                        self.post(id)?.ticket == Some(parent)
                            || self.topic(id)?.root.ticket == Some(parent)
                    }
                    _ => false,
                }
            }
        } else {
            false
        };
        let until = until.filter(|_| !about_parent);
        self.write_merge_hold(slice, true, &hold.by, Some(&hold.why), until.as_deref())?;
        if until.is_some() {
            // Preserve the original trigger's observation window and any fact
            // already met or found impossible before the split.
            self.conn.execute(
                "UPDATE merge_holds SET (since, until_trigger, until_seq, until_post, until_met_at, until_never_at) =
                 (SELECT since, until_trigger, until_seq, until_post, until_met_at, until_never_at
                  FROM merge_holds WHERE ticket_id = ?2) WHERE ticket_id = ?1",
                params![slice.0, parent.0],
            )?;
        }
        Ok(())
    }

    /// Set a merge hold on an open ticket, running or not, or clear it with
    /// `set` false. A second set replaces the first's `by`, `why` and
    /// `since`. A lane may do neither. Appends [`TICKET_MERGE_HOLD`] in the
    /// same transaction.
    pub fn set_merge_hold(
        &self,
        id: TicketId,
        set: bool,
        by: &str,
        why: Option<&str>,
    ) -> Result<EventRow, StoreError> {
        self.write_merge_hold(id, set, by, why, None)
    }

    /// [`Store::set_merge_hold`], naming `until` on the event.
    fn write_merge_hold(
        &self,
        id: TicketId,
        set: bool,
        by: &str,
        why: Option<&str>,
        until: Option<&str>,
    ) -> Result<EventRow, StoreError> {
        let refuse = |reason: String| StoreError::Refused { ticket: id, reason };
        if by.starts_with("lane:") {
            return Err(refuse(format!("{by} may not hold or release a merge")));
        }
        if let Some(reason) = why.and_then(bad_why) {
            return Err(refuse(reason));
        }
        let why = why.map(str::trim).filter(|why| !why.is_empty());
        let tx = self.join()?;
        if self.ticket(id)?.state == TicketState::Closed {
            return Err(StoreError::Closed(id));
        }
        if set && self.merge_under_way(id)? {
            return Err(refuse(
                "the merge call is under way; set the hold when it ends".to_string(),
            ));
        }
        match (set, why) {
            (true, None) => {
                return Err(refuse(
                    "a merge hold needs --why: one line on what the merge waits for".to_string(),
                ));
            }
            (true, Some(why)) => {
                self.conn.execute(
                    "INSERT INTO merge_holds (ticket_id, by, why, since) VALUES (?1, ?2, ?3, ?4)
                     ON CONFLICT (ticket_id) DO UPDATE SET by = excluded.by,
                         why = excluded.why, since = excluded.since, until_trigger = NULL,
                         until_seq = NULL, until_post = NULL, until_met_at = NULL,
                         until_never_at = NULL",
                    params![id.0, by, why, self.now().0],
                )?;
            }
            (false, _) => {
                self.conn
                    .execute("DELETE FROM merge_holds WHERE ticket_id = ?1", [id.0])?;
            }
        }
        let mut payload = serde_json::json!({ "by": by, "set": set, "why": why.filter(|_| set) });
        if let Some(until) = until {
            payload["until"] = until.into();
        }
        let row = self.append_event(id, TICKET_MERGE_HOLD, &payload)?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(row)
    }

    /// Begin the merge call under the claim, as one transaction: the ticket's
    /// merge hold when it has one (nothing is begun), else a record that the
    /// call is under way, which a hold set or a placement made meanwhile is
    /// refused for. `placements` is how many `ticket.placed` the pass read: a
    /// newer one stops the merge, as a hold does (t-1773). The
    /// record has no expiry, as the call can outlast the lease, and a new
    /// claim of the ticket does not clear it: it ends with
    /// [`Store::end_merge`] (the call's end, or the pass's end, which covers
    /// a panic), the ticket's close, or a new run of yardd, which has no
    /// pass left running.
    pub(crate) fn begin_merge(
        &self,
        held: Held<'_>,
        placements: u32,
    ) -> Result<Option<MergeStop>, StoreError> {
        self.while_held(held, || {
            let by = self.open_blockers(held.ticket)?;
            if !by.is_empty() {
                return Err(StoreError::Blocked {
                    ticket: held.ticket,
                    by,
                });
            }
            if let Some(hold) = self.merge_hold(held.ticket)? {
                return Ok(Some(MergeStop::Held(hold)));
            }
            if self.placed_since(held.ticket, placements)? {
                return Ok(Some(MergeStop::Placed));
            }
            self.conn.execute(
                "INSERT OR IGNORE INTO merge_attempts (ticket_id) VALUES (?1)",
                [held.ticket.0],
            )?;
            Ok(None)
        })
    }

    /// The merge call has ended, whatever it answered.
    pub(crate) fn end_merge(&self, id: TicketId) -> Result<(), StoreError> {
        self.conn
            .execute("DELETE FROM merge_attempts WHERE ticket_id = ?1", [id.0])?;
        Ok(())
    }

    /// Whether the ticket holds more `ticket.placed` than `read`.
    pub(super) fn placed_since(&self, id: TicketId, read: u32) -> Result<bool, StoreError> {
        let placed: u32 = self.conn.query_row(
            "SELECT COUNT(*) FROM events WHERE ticket_id = ?1 AND name = 'ticket.placed'",
            [id.0],
            |row| row.get(0),
        )?;
        Ok(placed > read)
    }

    /// Whether a merge call began and has not ended.
    pub(super) fn merge_under_way(&self, id: TicketId) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM merge_attempts WHERE ticket_id = ?1)",
            [id.0],
            |row| row.get(0),
        )?)
    }

    /// The ticket's merge hold, or `None`.
    pub fn merge_hold(&self, id: TicketId) -> Result<Option<MergeHold>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT by, why, since FROM merge_holds WHERE ticket_id = ?1",
                [id.0],
                |row| {
                    Ok(MergeHold {
                        by: row.get(0)?,
                        why: row.get(1)?,
                        since: Timestamp(row.get(2)?),
                    })
                },
            )
            .optional()?)
    }

    /// Every open ticket's merge hold, by ticket id.
    pub(crate) fn merge_holds(&self) -> Result<Vec<(TicketId, MergeHold)>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT m.ticket_id, m.by, m.why, m.since FROM merge_holds m
             JOIN tickets t ON t.id = m.ticket_id
             WHERE t.state = ?1 ORDER BY m.ticket_id",
        )?;
        let open = super::text(&TicketState::Open)?;
        let holds = statement
            .query_map([open], |row| {
                Ok((
                    TicketId(row.get(0)?),
                    MergeHold {
                        by: row.get(1)?,
                        why: row.get(2)?,
                        since: Timestamp(row.get(3)?),
                    },
                ))
            })?
            .collect::<Result<_, _>>()?;
        Ok(holds)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testing::{store, ticket};

    fn split_held_parent(store: &Store, parent: TicketId) -> Vec<TicketId> {
        crate::dispatcher::park_here(
            store,
            parent,
            crate::conductor::ParkReason::TooBig,
            "split needed".to_string(),
        )
        .unwrap();
        store
            .split_by_hand(
                parent,
                "admin",
                &serde_json::json!([
                    {"title": "first", "body": "first slice", "leaves": "main green"},
                    {"title": "second", "body": "second slice", "leaves": "main green"}
                ]),
            )
            .unwrap()
    }

    fn hold_post(store: &Store, parent: TicketId, kind: crate::store::posts::PostKind) -> i64 {
        store
            .new_post(&crate::store::NewPost {
                sender: "surveyor".to_string(),
                addressee: Some("owner".to_string()),
                kind,
                ticket: Some(parent),
                reply_to: None,
                body: "migration ready?".to_string(),
            })
            .unwrap()
            .id
    }

    #[test]
    fn split_holds_observe_events_and_posts_between_setting_and_splitting() {
        use crate::store::posts::PostKind;

        for post in [false, true] {
            let (store, _) = store();
            let parent = ticket(&store, "parent", &[]).id;
            let other = ticket(&store, "watched", &[]).id;
            let trigger = if post {
                format!("post:post:{other}")
            } else {
                format!("ticket:{other}:parked")
            };
            store
                .set_merge_hold_until(parent, "owner", Some("migration pending"), &trigger, &[])
                .unwrap();
            // The clock does not advance: the copied sequence/post baselines,
            // not a timestamp or an event after the split, must catch this.
            if post {
                hold_post(&store, other, PostKind::Post);
            } else {
                crate::dispatcher::park_here(
                    &store,
                    other,
                    crate::conductor::ParkReason::TooBig,
                    "watched event".to_string(),
                )
                .unwrap();
            }
            let slices = split_held_parent(&store, parent);
            assert!(store.merge_hold(parent).unwrap().is_some());
            store.settle_merge_holds(&[]).unwrap();
            assert!(store.merge_hold(parent).unwrap().is_none());
            for slice in slices {
                assert!(store.merge_hold(slice).unwrap().is_none(), "{trigger}");
            }
        }
    }

    #[test]
    fn split_holds_copy_the_complete_trigger_observation_state() {
        for (met, never) in [(None, None), (Some(123_i64), None), (None, Some(456_i64))] {
            let (store, _) = store();
            let parent = ticket(&store, "parent", &[]).id;
            let other = ticket(&store, "watched", &[]).id;
            store
                .set_merge_hold_until(
                    parent,
                    "admin",
                    Some("migration pending"),
                    &format!("ticket:{other}:closed"),
                    &[],
                )
                .unwrap();
            // Include already recorded met/never states, which are persisted
            // independently of the trigger's event and post observation window.
            store.conn.execute(
                "UPDATE merge_holds SET until_met_at = ?2, until_never_at = ?3 WHERE ticket_id = ?1",
                params![parent.0, met, never],
            ).unwrap();
            let snapshot = |id: TicketId| {
                store.conn.query_row(
                    "SELECT since, until_seq, until_post, until_met_at, until_never_at FROM merge_holds WHERE ticket_id = ?1",
                    [id.0],
                    |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?, row.get::<_, i64>(2)?, row.get::<_, Option<i64>>(3)?, row.get::<_, Option<i64>>(4)?)),
                ).unwrap()
            };
            let expected = snapshot(parent);
            for slice in split_held_parent(&store, parent) {
                assert_eq!(snapshot(slice), expected);
            }
        }
    }

    #[test]
    fn split_holds_drop_triggers_about_parent_jobs_and_posts() {
        use crate::ports::job_runner::JobKind;
        use crate::store::posts::PostKind;

        for form in ["job", "topic", "question", "alert", "post"] {
            let (store, _) = store();
            let parent = ticket(&store, "parent", &[]).id;
            let trigger = match form {
                "job" => {
                    let run = store.start_run(parent, "test-host").unwrap();
                    let job = store.new_job(run, parent, JobKind::Build).unwrap().id;
                    format!("job:{job}:ended")
                }
                "topic" => format!("topic:{}:closed", hold_post(&store, parent, PostKind::Post)),
                "question" => format!(
                    "question:{}:answered",
                    hold_post(&store, parent, PostKind::Question)
                ),
                "alert" => format!(
                    "alert:{}:resolved",
                    hold_post(&store, parent, PostKind::Alert)
                ),
                "post" => format!("post:post:{parent}"),
                _ => unreachable!(),
            };
            store
                .set_merge_hold_until(parent, "admin", Some("migration pending"), &trigger, &[])
                .unwrap();
            let slices = split_held_parent(&store, parent);
            store.close_ticket(parent).unwrap();
            store.settle_merge_holds(&[]).unwrap();
            for slice in slices {
                let hold = store.merge_hold(slice).unwrap().unwrap();
                assert_eq!(
                    (hold.by.as_str(), hold.why.as_str()),
                    ("admin", "migration pending")
                );
                assert_eq!(store.merge_hold_until(slice).unwrap(), None, "{trigger}");
                let event = store
                    .events(slice)
                    .unwrap()
                    .into_iter()
                    .find(|event| event.name == TICKET_MERGE_HOLD)
                    .unwrap();
                assert!(event.payload.get("until").is_none(), "{trigger}");
            }
        }
    }

    #[test]
    fn a_merge_hold_is_set_replaced_and_cleared_with_its_events() {
        let (store, _clock) = store();
        let id = ticket(&store, "held", &[]).id;
        assert_eq!(store.merge_hold(id).unwrap(), None);

        store
            .set_merge_hold(id, true, "flywheel", Some("wait a week"))
            .unwrap();
        let hold = store.merge_hold(id).unwrap().unwrap();
        assert_eq!(
            (hold.by.as_str(), hold.why.as_str()),
            ("flywheel", "wait a week")
        );
        assert_eq!(store.merge_holds().unwrap(), vec![(id, hold)]);
        // A merge hold does not keep the ticket off the ready list.
        assert!(!store.is_held(id).unwrap());
        assert_eq!(store.ready_list().unwrap().len(), 1);

        store
            .set_merge_hold(id, true, "surveyor", Some("two weeks"))
            .unwrap();
        assert_eq!(store.merge_hold(id).unwrap().unwrap().by, "surveyor");

        store.set_merge_hold(id, false, "surveyor", None).unwrap();
        assert_eq!(store.merge_hold(id).unwrap(), None);

        let events: Vec<_> = store
            .events(id)
            .unwrap()
            .into_iter()
            .filter(|event| event.name == TICKET_MERGE_HOLD)
            .map(|event| event.payload)
            .collect();
        assert_eq!(
            events,
            [
                serde_json::json!({"by": "flywheel", "set": true, "why": "wait a week"}),
                serde_json::json!({"by": "surveyor", "set": true, "why": "two weeks"}),
                serde_json::json!({"by": "surveyor", "set": false, "why": null}),
            ]
        );
    }

    #[test]
    fn a_merge_hold_needs_a_why_and_no_lane_sets_it() {
        let (store, _clock) = store();
        let id = ticket(&store, "held", &[]).id;
        for (by, why) in [
            ("flywheel", None),
            ("flywheel", Some(" ")),
            ("lane:a", Some("x")),
        ] {
            assert!(matches!(
                store.set_merge_hold(id, true, by, why),
                Err(StoreError::Refused { .. })
            ));
        }
        assert_eq!(store.merge_hold(id).unwrap(), None);
    }

    #[test]
    fn a_merge_hold_is_set_on_a_running_ticket_and_ends_with_it() {
        let (store, _clock) = store();
        let id = ticket(&store, "running", &[]).id;
        store
            .claim(id, "lane-a", std::time::Duration::from_secs(60))
            .unwrap();
        store
            .set_merge_hold(id, true, "flywheel", Some("measure first"))
            .unwrap();
        assert!(store.merge_hold(id).unwrap().is_some());

        store.close_ticket(id).unwrap();
        assert_eq!(store.merge_hold(id).unwrap(), None);
        assert!(store.merge_holds().unwrap().is_empty());
    }

    #[test]
    fn a_blocker_added_before_the_merge_call_stops_the_call() {
        let (store, _) = store();
        let id = ticket(&store, "merging", &[]).id;
        let blocker = ticket(&store, "blocker", &[]).id;
        let lease = std::time::Duration::from_secs(60);
        store.claim(id, "lane-a", lease).unwrap();
        store.block(id, blocker).unwrap();
        let held = Held {
            ticket: id,
            holder: "lane-a",
            lease,
        };
        assert!(matches!(
            store.begin_merge(held, 0),
            Err(StoreError::Blocked { .. })
        ));
        store.unblock(id, blocker).unwrap();
        assert_eq!(store.begin_merge(held, 0).unwrap(), None);
        store.end_merge(id).unwrap();
    }

    #[test]
    fn a_hold_set_during_the_merge_call_is_refused_and_one_set_before_stops_it() {
        let (store, clock) = store();
        let id = ticket(&store, "merging", &[]).id;
        let lease = std::time::Duration::from_secs(60);
        store.claim(id, "lane-a", lease).unwrap();
        let held = Held {
            ticket: id,
            holder: "lane-a",
            lease,
        };

        // A hold set before the call begins stops it, and nothing begins.
        store
            .set_merge_hold(id, true, "flywheel", Some("first"))
            .unwrap();
        let Some(MergeStop::Held(hold)) = store.begin_merge(held, 0).unwrap() else {
            panic!("the hold stops the merge");
        };
        assert_eq!((hold.why.as_str(), hold.by.as_str()), ("first", "flywheel"));
        store.set_merge_hold(id, false, "flywheel", None).unwrap();

        // With no hold the call begins; a hold is then refused, and set once
        // the call ends.
        assert_eq!(store.begin_merge(held, 0).unwrap(), None);
        assert!(matches!(
            store.set_merge_hold(id, true, "flywheel", Some("late")),
            Err(StoreError::Refused { .. })
        ));
        assert_eq!(store.merge_hold(id).unwrap(), None);
        store.end_merge(id).unwrap();
        store
            .set_merge_hold(id, true, "flywheel", Some("late"))
            .unwrap();

        // A call that outlasts its lease still refuses a hold: the pass can
        // be alive, and its call would land past the hold.
        store.set_merge_hold(id, false, "flywheel", None).unwrap();
        assert_eq!(store.begin_merge(held, 0).unwrap(), None);
        clock.advance(lease + std::time::Duration::from_secs(1));
        assert!(matches!(
            store.set_merge_hold(id, true, "flywheel", Some("too late")),
            Err(StoreError::Refused { .. })
        ));
        // Another claim of the ticket does not end the call: the old pass
        // can be alive, so a hold is refused inside the call.
        store.claim(id, "lane-b", lease).unwrap();
        assert!(matches!(
            store.set_merge_hold(id, true, "flywheel", Some("still inside")),
            Err(StoreError::Refused { .. })
        ));
        assert_eq!(store.merge_hold(id).unwrap(), None);
        // It ends with the pass, or with a new run of yardd.
        store.start_yardd_run().unwrap();
        store
            .set_merge_hold(id, true, "flywheel", Some("after the call"))
            .unwrap();
    }

    /// t-1773: a placement and the merge's start are ordered as a hold and it
    /// are. One the pass did not read stops the call; one made during the
    /// call is refused and writes nothing.
    #[test]
    fn a_placement_the_pass_did_not_read_stops_the_call_and_one_during_it_is_refused() {
        let (store, _clock) = store();
        let id = ticket(&store, "merging", &[]).id;
        let lease = std::time::Duration::from_secs(60);
        store.claim(id, "lane-a", lease).unwrap();
        let held = Held {
            ticket: id,
            holder: "lane-a",
            lease,
        };
        let place = || store.place_ticket(id, "code_review", "flywheel", "D-1-1", |_| Ok(()));

        place().unwrap();
        assert_eq!(store.begin_merge(held, 0).unwrap(), Some(MergeStop::Placed));
        // Nothing began, so a second placement is taken.
        place().unwrap();
        assert_eq!(store.begin_merge(held, 2).unwrap(), None);

        let before = store.events(id).unwrap().len();
        let error = place().unwrap_err().to_string();
        assert!(error.contains("the merge call is under way"), "{error}");
        assert_eq!(store.events(id).unwrap().len(), before);

        // The call ended with no merge: the ticket can be placed again.
        store.end_merge(id).unwrap();
        place().unwrap();
        // Once merged it cannot.
        store
            .append_event(id, "merge.done", &serde_json::json!({}))
            .unwrap();
        let error = place().unwrap_err().to_string();
        assert!(error.contains("has merged"), "{error}");
    }
}
