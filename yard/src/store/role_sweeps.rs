//! The shared role sweep (docs/design/roles.md section 3, "The shared
//! sweep"): what waits for a role's boundary, the frozen parts its runs take,
//! and what a part's end returns. Edited for which items join a part, how a
//! part splits, and its record. What an item is stays with
//! `commitments/reminders.rs`, `alerts/batches.rs` and `parks.rs`; the model and the
//! brief of a part's run are `activations`' and `brief`'s.

use std::borrow::Cow;
use std::collections::BTreeMap;

use rusqlite::{OptionalExtension, params};

use crate::store::{Activation, Commitment, CommitmentState, EventRow, Store, StoreError, Subject};
use crate::store::{SubjectKind, Wake};
use crate::values::ids::{Priority, TicketId, Timestamp};

mod patient;
mod posts;
mod timing;

const YARDD: &str = "yardd";

/// One item of a part, as the launch recheck finds it.
#[derive(Debug, Clone)]
pub(crate) enum SweepItem {
    /// A timed reminder, or an event reminder that fires once.
    Reminder(Commitment),
    /// One match of a repeating event reminder, by its `due` post.
    Fire(i64, Commitment),
    /// An alert's post.
    Alert(i64),
    /// An answer-seeking post from another role, for this recipient.
    Post(i64),
    /// A stopped ticket, by its `parked` or `spend.stopped` event.
    Stop {
        seq: i64,
        ticket: TicketId,
        /// As `park_reasons` names it.
        reason: String,
    },
}

impl SweepItem {
    fn key(&self) -> (&'static str, i64) {
        match self {
            SweepItem::Reminder(one) => ("reminder", one.id),
            SweepItem::Fire(post, _) => ("fire", *post),
            SweepItem::Post(post) => ("post", *post),
            SweepItem::Alert(post) => ("alert", *post),
            SweepItem::Stop { seq, .. } => ("stop", *seq),
        }
    }

    /// As its run names it: `C-<id>`, an alert's `P-<id>`, or a stopped
    /// ticket's `t-<id>`.
    pub(crate) fn name(&self) -> String {
        match self {
            SweepItem::Reminder(one) | SweepItem::Fire(_, one) => one.name(),
            SweepItem::Post(post) | SweepItem::Alert(post) => format!("P-{post}"),
            SweepItem::Stop { ticket, .. } => ticket.to_string(),
        }
    }

    /// Whether it stays open until its run answers or closes it: a repeating
    /// reminder's fire is met by the run's clean end.
    pub(crate) fn needs_answer(&self) -> bool {
        match self {
            SweepItem::Reminder(one) => !one.repeat,
            SweepItem::Fire(..) => false,
            SweepItem::Post(_) | SweepItem::Alert(_) | SweepItem::Stop { .. } => true,
        }
    }

    /// The `[roles.<name>.wake_models]` key its run would read.
    pub(crate) fn wake_key(&self) -> Cow<'static, str> {
        match self {
            SweepItem::Post(_) => "post".into(),
            SweepItem::Alert(_) => "alert".into(),
            SweepItem::Stop { reason, .. } => format!("park.{reason}").into(),
            SweepItem::Reminder(_) | SweepItem::Fire(..) => "reminder".into(),
        }
    }

    /// Whether `hand-up --only <given>` means it: by its name, or for one
    /// match of a repeating reminder by the match's `P-<post>`, which that
    /// reminder's other matches do not share.
    fn is_named(&self, given: &str) -> bool {
        self.name() == given
            || matches!(self, SweepItem::Fire(post, _) if format!("P-{post}") == given)
    }

    /// Added with `--normal-model`.
    pub(crate) fn normal_model(&self) -> bool {
        match self {
            SweepItem::Reminder(one) | SweepItem::Fire(_, one) => one.normal_model,
            SweepItem::Post(_) | SweepItem::Alert(_) | SweepItem::Stop { .. } => false,
        }
    }
}

/// What one part's runs cost.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SweepCost {
    /// How many members its run started with.
    pub(crate) members: i64,
    pub(crate) cost_usd: f64,
}

fn part_subject(batch: i64) -> Subject {
    Subject {
        kind: SubjectKind::Due,
        id: Some(batch),
        wake: Some(Wake::Sweep),
    }
}

type Waiting = (String, String, i64, i64);

impl Store {
    /// The sweeps of one tick. With the shared sweep off, alerts and timed
    /// reminders each keep their own.
    pub(crate) fn sweep_roles(&self) -> Result<(), StoreError> {
        let minutes = self.routing.sweep.minutes;
        if minutes == 0 {
            self.start_waiting_posts()?;
            self.start_waiting_fires()?;
            self.start_waiting_stops()?;
            self.sweep_alerts()?;
            return self.sweep_reminders();
        }
        let width = i64::try_from(minutes).unwrap_or(i64::MAX / 60_000) * 60_000;
        let boundary = self.now().0.div_euclid(width) * width;
        self.joined(|| self.sweep_shared(boundary))
    }

    /// Freeze what waits since `boundary` or before, the longest waiting
    /// first, in parts of `sweep_max_members`, each with its run. A role's
    /// boundary that has a part takes no more members. Patient members alone
    /// make none until one has waited its time.
    fn sweep_shared(&self, boundary: i64) -> Result<(), StoreError> {
        self.clear_closed_alerts()?;
        let mut roles = BTreeMap::<String, Vec<(String, i64, i64)>>::new();
        for (role, kind, item, since) in self.waiting_items(boundary)? {
            if self.activating(&role).is_none() {
                continue;
            }
            if kind == "alert"
                && (self.routing.unbudgeted.contains(&role) || !self.batch_alert_current(item)?)
            {
                continue;
            }
            // One lifted, closed or taken over since waits no more.
            if kind == "stop" && self.current_stop(item, &role)?.is_none() {
                self.stop_waiting(&kind, item)?;
                continue;
            }
            if kind == "post" && !self.post_sweep_current(item, &role)? {
                self.conn.execute(
                    "DELETE FROM post_waits WHERE role = ?1 AND post = ?2",
                    params![role, item],
                )?;
                continue;
            }
            roles.entry(role).or_default().push((kind, item, since));
        }
        for (role, items) in roles {
            let taken: bool = self.conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM role_batches WHERE role = ?1 AND sweep_at = ?2)",
                params![role, boundary],
                |row| row.get(0),
            )?;
            if taken || !self.boundary_launches(&items, boundary)? {
                continue;
            }
            for part in items.chunks(self.routing.sweep.max_members.max(1)) {
                let batch = self.new_part(&role, boundary, false)?;
                for (kind, item, since) in part {
                    self.conn.execute(
                        "INSERT INTO role_batch_members (batch, kind, item, waiting_since)
                         VALUES (?1, ?2, ?3, ?4)",
                        params![batch, kind, item, since],
                    )?;
                    self.stop_waiting(kind, *item)?;
                    if kind == "post" {
                        self.conn.execute(
                            "DELETE FROM post_waits WHERE role = ?1 AND post = ?2",
                            params![role, item],
                        )?;
                    }
                }
                self.queue_activation(&role, part_subject(batch), None, false, YARDD)?;
            }
        }
        Ok(())
    }

    /// Role, kind, item and since when, of all that waits and is in no
    /// unfinished batch. An alert two clean runs left is not tried again.
    fn waiting_items(&self, boundary: i64) -> Result<Vec<Waiting>, StoreError> {
        let mut statement = self.conn.prepare(
            "WITH held AS (SELECT m.kind, m.item FROM role_batch_members m
                 JOIN role_batches b ON b.id = m.batch WHERE b.ended_at IS NULL)
             SELECT c.role, 'reminder' AS kind, c.id AS item, c.waiting_since AS since
             FROM commitments c
             WHERE c.waiting_since <= ?1 AND c.state IN ('open', 'fired')
               AND NOT EXISTS (SELECT 1 FROM held WHERE kind = 'reminder' AND item = c.id)
               AND NOT EXISTS (SELECT 1 FROM reminder_batch_members m
                 JOIN reminder_batches b ON b.id = m.batch
                 WHERE m.commitment = c.id AND b.ended_at IS NULL)
             UNION ALL
             SELECT p.addressee, 'fire', w.post, w.waiting_since
             FROM fire_waits w JOIN posts p ON p.id = w.post
             WHERE w.waiting_since <= ?1
             UNION ALL
             SELECT d.role, 'alert', d.post, p.at
             FROM alert_delivery d JOIN posts p ON p.id = d.post
             WHERE d.batched = 1 AND d.answered_by IS NULL AND p.at <= ?1
               AND NOT EXISTS (SELECT 1 FROM role_batch_members m
                 JOIN role_batches b ON b.id = m.batch
                 WHERE m.kind = 'alert' AND m.item = d.post
                   AND (b.ended_at IS NULL OR b.ended_at > ?1))
               AND NOT EXISTS (SELECT 1 FROM alert_batch_members m
                 JOIN alert_batches b ON b.id = m.batch
                 WHERE m.post = d.post AND (b.ended_at IS NULL OR b.ended_at > ?1))
               AND (SELECT count(*) FROM role_batch_members m
                 JOIN role_batches b ON b.id = m.batch
                 WHERE m.kind = 'alert' AND m.item = d.post AND m.handed = 0
                   AND b.clean = 1) < 2
             UNION ALL
             SELECT w.role, 'stop', w.stop, w.waiting_since
             FROM stop_waits w
             WHERE w.waiting_since <= ?1
               AND NOT EXISTS (SELECT 1 FROM role_batch_members m
                 JOIN role_batches b ON b.id = m.batch
                 WHERE m.kind = 'stop' AND m.item = w.stop AND b.role = w.role
                   AND b.ended_at IS NULL)
             UNION ALL
             SELECT w.role, 'post', w.post, w.waiting_since FROM post_waits w
             WHERE w.waiting_since <= ?1 AND NOT EXISTS (
               SELECT 1 FROM role_batch_members m JOIN role_batches b ON b.id = m.batch
               WHERE m.kind = 'post' AND m.item = w.post AND b.role = w.role
                 AND b.ended_at IS NULL)
             ORDER BY 1, 4, 2, 3",
        )?;
        Ok(statement
            .query_map([boundary], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })?
            .collect::<Result<_, _>>()?)
    }

    fn stop_waiting(&self, kind: &str, item: i64) -> Result<(), StoreError> {
        let sql = match kind {
            "reminder" => "UPDATE commitments SET waiting_since = NULL WHERE id = ?1",
            "fire" => "DELETE FROM fire_waits WHERE post = ?1",
            "stop" => "DELETE FROM stop_waits WHERE stop = ?1",
            _ => return Ok(()),
        };
        self.conn.execute(sql, [item])?;
        Ok(())
    }

    /// Leave a repeating event reminder's match for the next sweep.
    pub(in crate::store) fn wait_fire(&self, post: i64, at: Timestamp) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT OR IGNORE INTO fire_waits (post, waiting_since) VALUES (?1, ?2)",
            params![post, at.0],
        )?;
        Ok(())
    }

    /// The sweep was turned off: each match still waiting starts its own run,
    /// as one does with it off.
    fn start_waiting_fires(&self) -> Result<(), StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT w.post, p.addressee FROM fire_waits w JOIN posts p ON p.id = w.post
             ORDER BY w.post",
        )?;
        let waiting = statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<Vec<(i64, String)>, _>>()?;
        drop(statement);
        for (post, role) in waiting {
            if self.activating(&role).is_none() {
                continue;
            }
            let subject = Subject {
                kind: SubjectKind::Due,
                id: Some(post),
                wake: Some(Wake::Fire),
            };
            self.joined(|| {
                self.stop_waiting("fire", post)?;
                let ticket = self.post(post)?.ticket;
                self.queue_activation(&role, subject, ticket, false, YARDD)
            })?;
        }
        Ok(())
    }

    /// Stop `seq` of `ticket` is `taker`'s to act on: leave it for the role's
    /// next sweep, or start its run at once when the shared sweep is off, the
    /// owner's own act caused it, the ticket is urgent or the stop is a
    /// denied one. For the caller's transaction.
    pub(in crate::store) fn take_stop(
        &self,
        taker: &str,
        ticket: TicketId,
        seq: i64,
    ) -> Result<(), StoreError> {
        let waits = self.routing.sweep.minutes > 0
            && !self.owner_wake.get()
            && self.ticket(ticket)?.priority != Priority::Urgent
            && self.stop_at(seq)?.is_some_and(|(_, why)| why != "denied");
        if !waits {
            return self.start_stop(taker, ticket, seq);
        }
        // The ticket's newest stop takes the place of one still waiting.
        self.conn.execute(
            "INSERT INTO stop_waits (ticket, stop, role, waiting_since) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (ticket) DO UPDATE SET stop = excluded.stop, role = excluded.role",
            params![ticket.0, seq, taker, self.now().0],
        )?;
        Ok(())
    }

    fn start_stop(&self, taker: &str, ticket: TicketId, seq: i64) -> Result<(), StoreError> {
        self.conn
            .execute("DELETE FROM stop_waits WHERE ticket = ?1", [ticket.0])?;
        let subject = Subject::of(SubjectKind::Park, Some(seq));
        self.queue_activation(taker, subject, Some(ticket), false, YARDD)?;
        Ok(())
    }

    /// `ticket` became urgent: its stop waits no longer, for a boundary or in
    /// a part whose run has not started. For the caller's transaction.
    pub(in crate::store) fn start_waiting_stop(&self, ticket: TicketId) -> Result<(), StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT role, stop FROM stop_waits WHERE ticket = ?1
             UNION
             SELECT b.role, m.item FROM role_batch_members m
             JOIN role_batches b ON b.id = m.batch
             JOIN events e ON e.seq = m.item
             WHERE m.kind = 'stop' AND e.ticket_id = ?1 AND m.launched = 0
               AND m.handed = 0 AND b.ended_at IS NULL
             ORDER BY 2 DESC",
        )?;
        let waiting = statement
            .query_map([ticket.0], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<Vec<(String, i64)>, _>>()?;
        drop(statement);
        let mut started = false;
        for (role, seq) in waiting {
            if self.activating(&role).is_none() {
                continue;
            }
            let current = self.current_stop(seq, &role)?.is_some();
            self.conn.execute(
                "DELETE FROM role_batch_members
                 WHERE kind = 'stop' AND item = ?1 AND launched = 0 AND handed = 0
                   AND batch IN (SELECT id FROM role_batches
                                 WHERE role = ?2 AND ended_at IS NULL)",
                params![seq, role],
            )?;
            self.stop_waiting("stop", seq)?;
            // The newest one that still stands is the ticket's run.
            if current && !started {
                self.start_stop(&role, ticket, seq)?;
                started = true;
            }
        }
        Ok(())
    }

    /// The sweep was turned off: each stop still waiting starts its own run.
    fn start_waiting_stops(&self) -> Result<(), StoreError> {
        let waiting = self
            .conn
            .prepare("SELECT ticket FROM stop_waits ORDER BY waiting_since, stop")?
            .query_map([], |row| Ok(TicketId(row.get(0)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        for ticket in waiting {
            self.joined(|| self.start_waiting_stop(ticket))?;
        }
        Ok(())
    }

    /// The `parked` or `spend.stopped` event `seq`, None for any other.
    pub fn stop_event(&self, seq: i64) -> Result<Option<EventRow>, StoreError> {
        let found: Option<(i64, String, String, i64)> = self
            .conn
            .query_row(
                "SELECT ticket_id, name, payload, at FROM events
                 WHERE seq = ?1 AND name IN ('parked', 'spend.stopped')",
                [seq],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()?;
        found
            .map(|(ticket, name, payload, at)| {
                Ok(EventRow {
                    seq,
                    ticket: TicketId(ticket),
                    name,
                    payload: serde_json::from_str(&payload)?,
                    at: Timestamp(at),
                })
            })
            .transpose()
    }

    /// The ticket and reason of stop event `seq`.
    fn stop_at(&self, seq: i64) -> Result<Option<(TicketId, String)>, StoreError> {
        Ok(self.stop_event(seq)?.and_then(|event| {
            let reason = super::parks::stop_reason(&event.name, &event.payload)?;
            Some((event.ticket, reason))
        }))
    }

    /// Stop `seq` as an item, while its park stands and `role` is its taker.
    fn current_stop(&self, seq: i64, role: &str) -> Result<Option<SweepItem>, StoreError> {
        let Some((ticket, reason)) = self.stop_at(seq)? else {
            return Ok(None);
        };
        let taker: Option<String> = self
            .conn
            .query_row(
                "SELECT addressee FROM posts WHERE kind = 'park' AND ticket = ?1
                 ORDER BY id DESC LIMIT 1",
                [ticket.0],
                |row| row.get(0),
            )
            .optional()?;
        let noted: bool = self.conn.query_row(
            "SELECT EXISTS (
                 SELECT 1 FROM ticket_note_sequences n JOIN posts p ON p.id = n.post
                 WHERE p.ticket = ?1 AND p.sender = ?2 AND n.after_seq >= ?3
                   AND n.after_seq >= COALESCE((SELECT MAX(seq) FROM events
                       WHERE ticket_id = ?1 AND name = 'park.moved' AND seq >= ?3), ?3)
             )",
            params![ticket.0, role, seq],
            |row| row.get(0),
        )?;
        let current = !noted
            && taker.as_deref() == Some(role)
            && self.alert_current(Subject::of(SubjectKind::Park, Some(seq)))?;
        Ok(current.then_some(SweepItem::Stop {
            seq,
            ticket,
            reason,
        }))
    }

    /// A run of `role` left stop `seq`: it waits for the next sweep, unless
    /// two clean runs have left it or a newer stop of its ticket waits.
    fn return_stop(&self, seq: i64, ticket: TicketId, role: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT OR IGNORE INTO stop_waits (ticket, stop, role, waiting_since)
             SELECT ?1, ?2, ?3, ?4
             WHERE (SELECT count(*) FROM role_batch_members m
                    JOIN role_batches b ON b.id = m.batch
                    WHERE m.kind = 'stop' AND m.item = ?2 AND m.handed = 0
                      AND b.role = ?3 AND b.clean = 1) < 2",
            params![ticket.0, seq, role, self.now().0],
        )?;
        Ok(())
    }

    fn new_part(&self, role: &str, sweep_at: i64, normal: bool) -> Result<i64, StoreError> {
        Ok(self.conn.query_row(
            "INSERT INTO role_batches (role, sweep_at, part, normal)
             SELECT ?1, ?2, COALESCE(MAX(part), 0) + 1, ?3 FROM role_batches
             WHERE role = ?1 AND sweep_at = ?2
             RETURNING id",
            params![role, sweep_at, normal],
            |row| row.get(0),
        )?)
    }

    fn part_of(&self, batch: i64) -> Result<(String, i64, bool), StoreError> {
        self.conn
            .query_row(
                "SELECT role, sweep_at, normal FROM role_batches WHERE id = ?1",
                [batch],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?
            .ok_or_else(|| StoreError::BadSubject(part_subject(batch).to_string()))
    }

    /// Whether `batch` runs on the role's own model whatever its members.
    pub(crate) fn part_is_normal(&self, batch: i64) -> Result<bool, StoreError> {
        Ok(self.part_of(batch)?.2)
    }

    /// The members of part `batch` that are still open, in the order the
    /// sweep took them, without what its run handed on.
    pub(crate) fn current_sweep_items(&self, batch: i64) -> Result<Vec<SweepItem>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT kind, item FROM role_batch_members WHERE batch = ?1 AND handed = 0
             ORDER BY rowid",
        )?;
        let members = statement
            .query_map([batch], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<Vec<(String, i64)>, _>>()?;
        drop(statement);
        let role = self.part_of(batch)?.0;
        let mut current = Vec::new();
        for (kind, item) in members {
            match kind.as_str() {
                "alert" => {
                    if self.batch_alert_current(item)? {
                        current.push(SweepItem::Alert(item));
                    }
                }
                "post" => {
                    if self.post_sweep_current(item, &role)? {
                        current.push(SweepItem::Post(item));
                    }
                }
                "stop" => current.extend(self.current_stop(item, &role)?),
                "fire" => {
                    if let Some(one) = self.fire_commitment(item)?
                        && one.state == CommitmentState::Open
                    {
                        current.push(SweepItem::Fire(item, one));
                    }
                }
                _ => {
                    let one = self.commitment(item)?;
                    if matches!(one.state, CommitmentState::Open | CommitmentState::Fired) {
                        current.push(SweepItem::Reminder(one));
                    }
                }
            }
        }
        Ok(current)
    }

    /// Move `items` out of part `batch`, whose run has not started, to a
    /// further part of the same boundary with its own run, on the role's own
    /// model when `normal`.
    pub(crate) fn split_part(
        &self,
        batch: i64,
        items: &[SweepItem],
        normal: bool,
    ) -> Result<(), StoreError> {
        if items.is_empty() {
            return Ok(());
        }
        self.joined(|| {
            let (role, sweep_at, was_normal) = self.part_of(batch)?;
            let next = self.new_part(&role, sweep_at, normal || was_normal)?;
            for item in items {
                let (kind, id) = item.key();
                self.conn.execute(
                    "UPDATE role_batch_members SET batch = ?4
                     WHERE batch = ?1 AND kind = ?2 AND item = ?3",
                    params![batch, kind, id, next],
                )?;
            }
            self.queue_activation(&role, part_subject(next), None, false, YARDD)?;
            Ok(())
        })
    }

    /// The run of part `batch` is over and the normal model takes what it
    /// left, at once, with none open too.
    pub(in crate::store) fn hand_over_part(
        &self,
        row: &Activation,
        batch: i64,
    ) -> Result<(), StoreError> {
        let open = self.current_sweep_items(batch)?;
        let next = self.hand_on_items(batch, &open, None)?;
        self.end_role_batch(batch, true)?;
        let run = self.insert_activation(
            &row.role,
            part_subject(next),
            None,
            false,
            YARDD,
            None,
            None,
        )?;
        self.set_handed_from(run, row.id)
    }

    /// Hand `items` of part `batch`, whose run has begun, to a further part on
    /// the role's own model. The part keeps them on its record.
    fn hand_on_items(
        &self,
        batch: i64,
        items: &[SweepItem],
        why: Option<&str>,
    ) -> Result<i64, StoreError> {
        let (role, sweep_at, _) = self.part_of(batch)?;
        let next = self.new_part(&role, sweep_at, true)?;
        self.conn.execute(
            "UPDATE role_batches SET handed_why = ?2 WHERE id = ?1",
            params![next, why],
        )?;
        for item in items {
            let (kind, id) = item.key();
            self.conn.execute(
                "INSERT INTO role_batch_members (batch, kind, item, waiting_since)
                 SELECT ?4, kind, item, waiting_since FROM role_batch_members
                 WHERE batch = ?1 AND kind = ?2 AND item = ?3",
                params![batch, kind, id, next],
            )?;
            self.conn.execute(
                "UPDATE role_batch_members SET handed = 1
                 WHERE batch = ?1 AND kind = ?2 AND item = ?3",
                params![batch, kind, id],
            )?;
            self.stop_waiting(kind, id)?;
        }
        Ok(next)
    }

    /// `yard activation hand-up --only`: the members of running activation
    /// `id`'s part named in `names` go to the role's own model alone, at once;
    /// the run keeps the others. Naming every open item is a plain hand-up
    /// instead, as without `--only`. Returns true for that whole hand-up.
    pub(crate) fn hand_up_members(
        &self,
        id: i64,
        why: &str,
        names: &[String],
    ) -> Result<bool, StoreError> {
        let refused = |why: String| Err(StoreError::Activation(why));
        self.joined(|| {
            let why = self.check_hand_up(id, why)?;
            let row = self.activation(id)?;
            let subject = row.subject()?;
            let (Some(Wake::Sweep), Some(batch)) = (subject.wake, subject.id) else {
                return refused(
                    "--only is for a run of the shared sweep: hand up without it".into(),
                );
            };
            let (named, rest): (Vec<_>, Vec<_>) = self
                .current_sweep_items(batch)?
                .into_iter()
                .partition(|item| names.iter().any(|name| item.is_named(name)));
            if let Some(unknown) = names
                .iter()
                .find(|name| !named.iter().any(|item| item.is_named(name)))
            {
                return refused(format!("{unknown} is not an open item of this run"));
            }
            if rest.is_empty() {
                self.record_hand_up(id, &why, false)?;
                return Ok(true);
            }
            let next = self.hand_on_items(batch, &named, Some(&why))?;
            self.queue_activation(&row.role, part_subject(next), None, false, YARDD)?;
            Ok(false)
        })
    }

    /// Why a cheaper run handed part `batch`'s members up, if one did.
    pub(crate) fn handed_why(&self, batch: i64) -> Result<Option<String>, StoreError> {
        Ok(self.conn.query_row(
            "SELECT handed_why FROM role_batches WHERE id = ?1",
            [batch],
            |row| row.get(0),
        )?)
    }

    /// The member count and cost of the part `row` ran, None for a run of
    /// anything else.
    pub(crate) fn activation_sweep_cost(
        &self,
        row: &Activation,
    ) -> Result<Option<SweepCost>, StoreError> {
        let subject = row.subject()?;
        match (subject.wake, subject.id) {
            (Some(Wake::Sweep), Some(batch)) => self.sweep_cost(batch),
            _ => Ok(None),
        }
    }

    /// Part `batch`'s run starts with the members still open: they are marked
    /// as launched, whose budgets its tokens count in, and counted.
    pub(crate) fn record_part_members(&self, batch: i64) -> Result<(), StoreError> {
        self.joined(|| {
            let items = self.current_sweep_items(batch)?;
            for item in &items {
                let (kind, id) = item.key();
                self.conn.execute(
                    "UPDATE role_batch_members SET launched = 1
                     WHERE batch = ?1 AND kind = ?2 AND item = ?3",
                    params![batch, kind, id],
                )?;
            }
            self.conn.execute(
                "UPDATE role_batches SET members = ?2 WHERE id = ?1",
                params![batch, i64::try_from(items.len()).unwrap_or(i64::MAX)],
            )?;
            Ok(())
        })
    }

    /// Part `batch`'s run ended, or was dropped before it started. What it
    /// left returns as a reminder run's does; an alert by still being
    /// unanswered, and a stop by waiting again, until a second clean run
    /// leaves it.
    pub(in crate::store) fn end_role_batch(
        &self,
        batch: i64,
        clean: bool,
    ) -> Result<(), StoreError> {
        let left = self.current_sweep_items(batch)?;
        if self.conn.execute(
            "UPDATE role_batches SET ended_at = ?2, clean = ?3
             WHERE id = ?1 AND ended_at IS NULL",
            params![batch, self.now().0, clean],
        )? == 0
        {
            return Ok(());
        }
        let role = self.part_of(batch)?.0;
        for item in left {
            match item {
                SweepItem::Reminder(one) => self.return_reminder(one.id, clean)?,
                SweepItem::Fire(post, _) if !clean => self.wait_fire(post, self.now())?,
                SweepItem::Stop { seq, ticket, .. } => self.return_stop(seq, ticket, &role)?,
                SweepItem::Post(post) => self.return_post(post, &role)?,
                SweepItem::Fire(..) | SweepItem::Alert(_) => {}
            }
        }
        Ok(())
    }

    /// The member count and cost of part `batch`, None before its run starts.
    pub(crate) fn sweep_cost(&self, batch: i64) -> Result<Option<SweepCost>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT b.members, COALESCE((SELECT SUM(a.cost_usd) FROM activations a
                     WHERE a.subject_kind = 'due' AND a.subject_id = 'S-' || b.id), 0.0)
                 FROM role_batches b WHERE b.id = ?1 AND b.members IS NOT NULL",
                [batch],
                |row| {
                    Ok(SweepCost {
                        members: row.get(0)?,
                        cost_usd: row.get(1)?,
                    })
                },
            )
            .optional()?)
    }
}
