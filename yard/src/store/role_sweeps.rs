//! The shared role sweep (docs/design/roles.md section 3, "The shared
//! sweep"): what waits for a role's boundary, the frozen parts its runs take,
//! and what a part's end returns. Edited for which items join a part, how a
//! part splits, and its record. What an item is stays with
//! `commitments/reminders.rs` and `alerts/batches.rs`; the model and the
//! brief of a part's run are `activations`' and `brief`'s.

use std::collections::BTreeMap;

use rusqlite::{OptionalExtension, params};

use crate::store::{Activation, Commitment, CommitmentState, Store, StoreError, Subject};
use crate::store::{SubjectKind, Wake};
use crate::types::Timestamp;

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
}

impl SweepItem {
    fn key(&self) -> (&'static str, i64) {
        match self {
            SweepItem::Reminder(one) => ("reminder", one.id),
            SweepItem::Fire(post, _) => ("fire", *post),
            SweepItem::Alert(post) => ("alert", *post),
        }
    }

    /// As its run names it: `C-<id>`, or an alert's `P-<id>`.
    pub(crate) fn name(&self) -> String {
        match self {
            SweepItem::Reminder(one) | SweepItem::Fire(_, one) => one.name(),
            SweepItem::Alert(post) => format!("P-{post}"),
        }
    }

    /// Whether it stays open until its run answers or closes it: a repeating
    /// reminder's fire is met by the run's clean end.
    pub(crate) fn needs_answer(&self) -> bool {
        match self {
            SweepItem::Reminder(one) => !one.repeat,
            SweepItem::Fire(..) => false,
            SweepItem::Alert(_) => true,
        }
    }

    /// The `[roles.<name>.wake_models]` key its run would read.
    pub(crate) fn wake_key(&self) -> &'static str {
        match self {
            SweepItem::Alert(_) => "alert",
            _ => "reminder",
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
            SweepItem::Alert(_) => false,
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
            self.start_waiting_fires()?;
            self.sweep_alerts()?;
            return self.sweep_reminders();
        }
        let width = i64::try_from(minutes).unwrap_or(i64::MAX / 60_000) * 60_000;
        let boundary = self.now().0.div_euclid(width) * width;
        self.joined(|| self.sweep_shared(boundary))
    }

    /// Freeze what waits since `boundary` or before, the longest waiting
    /// first, in parts of `sweep_max_members`, each with its run. A role's
    /// boundary that has a part takes no more members.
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
            roles.entry(role).or_default().push((kind, item, since));
        }
        for (role, items) in roles {
            let taken: bool = self.conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM role_batches WHERE role = ?1 AND sweep_at = ?2)",
                params![role, boundary],
                |row| row.get(0),
            )?;
            if taken {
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
        let mut current = Vec::new();
        for (kind, item) in members {
            match kind.as_str() {
                "alert" => {
                    if self.batch_alert_current(item)? {
                        current.push(SweepItem::Alert(item));
                    }
                }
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
    /// the run keeps the others.
    pub(crate) fn hand_up_members(
        &self,
        id: i64,
        why: &str,
        names: &[String],
    ) -> Result<(), StoreError> {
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
                return refused(
                    "these are all the run's open items: hand up without --only".into(),
                );
            }
            let next = self.hand_on_items(batch, &named, Some(&why))?;
            self.queue_activation(&row.role, part_subject(next), None, false, YARDD)?;
            Ok(())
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
    /// unanswered, until a second clean run leaves it.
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
        for item in left {
            match item {
                SweepItem::Reminder(one) => self.return_reminder(one.id, clean)?,
                SweepItem::Fire(post, _) if !clean => self.wait_fire(post, self.now())?,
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
