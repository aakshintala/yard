//! Who hears of a stale park, and the last check (`docs/design/parks.md`,
//! section 4; t-1370, D-1370-1).
//!
//! A stale park's alert is a role alert to the taker's backup
//! (`alerts::AlertKind::StalePark`): the owner has it at once when there is
//! none there, and after [`BACKUP_MINUTES`] when the backup has neither
//! acted nor closed it with a reason. A park that stands 24 hours alerts the
//! owner once, whatever its roles declared. One stopped ticket has at most
//! one open owner card. Every clock is read from the store.

use rusqlite::{OptionalExtension, params};

use super::{OwnerWait, STALE_PARK_PREFIX};
use crate::store::alerts::{AlertKind, Raise, RoleAlert};
use crate::store::cards::{Card, duration_words};
use crate::store::parks::{PARK_MOVED, stop_reason};
use crate::store::posts::{OWNER, PostKind};
use crate::store::{EventRow, Labels, Park, Post, Store, StoreError, TicketState};
use crate::types::TicketId;

/// How long the backup has before the owner gets the card.
const BACKUP_MINUTES: i64 = 60;

/// How long a ticket stands parked before the owner hears of it.
const DAY_MS: i64 = 24 * 3_600_000;

/// The `role_alerts.kind` of the record that a park had its 24-hour alert:
/// open while the card of that alert is out.
const DAY_KIND: &str = "park_day";

/// The start of the key of a batch card (`alerts/owner_pass.rs`).
const BATCH_PREFIX: &str = "owner alerts ";

/// The events by which a role acts on a park (D-1370-1): an unpark, an
/// answer, a move, and a ruling that settles findings. A ruling recorded as a
/// decision is read from `decisions`.
const ACTIONS: &[&str] = &[
    crate::dispatcher::UNPARKED,
    "question.answered",
    "questions.answered",
    "findings.settled",
    PARK_MOVED,
];

/// The topic a stale alert's key names.
fn topic_of(key: &str) -> Option<i64> {
    key.strip_prefix(STALE_PARK_PREFIX)?
        .split(' ')
        .next()?
        .parse()
        .ok()
}

/// The key of the 24-hour alert of the stretch of `ticket` standing parked
/// that began at event `seq`.
fn day_key(ticket: TicketId, seq: i64) -> String {
    format!("park day {ticket} {seq}")
}

impl Store {
    /// Send `card`, the stale alert keyed `key` of `park`, to the taker's
    /// backup, or to the owner when there is none to take it. Nothing when
    /// it would go to an owner who holds the ticket's 24-hour card.
    pub(super) fn raise_stale_park(
        &self,
        park: &Park,
        key: String,
        card: Card,
    ) -> Result<Option<Post>, StoreError> {
        if self.backup_alerted(&key)? {
            return Ok(None);
        }
        if self.day_card_open(park.ticket)? {
            let there = match self.backup_of(&park.taker) {
                Some(backup) => self.reachable(&backup, None)?,
                None => false,
            };
            if !there {
                return Ok(None);
            }
        }
        self.raise_alert(Raise {
            kind: AlertKind::StalePark,
            key,
            card,
            ticket: Some(park.ticket),
            subject: Some(park.taker.clone()),
            away: None,
        })
    }

    /// Whether the alert keyed `key` was raised already, open or ended.
    pub(super) fn backup_alerted(&self, key: &str) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM role_alerts WHERE kind = ?1 AND key = ?2)",
            params![AlertKind::StalePark.word(), key],
            |row| row.get(0),
        )?)
    }

    /// Why the open backup alert `alert` of the park `park` has ended: what
    /// ends the owner's card, or the backup acting after it.
    fn backup_over(
        &self,
        park: Option<&Park>,
        alert: &RoleAlert,
    ) -> Result<Option<String>, StoreError> {
        let Some(park) = park else {
            return Ok(Some("The park ended.".to_string()));
        };
        // Sent straight to the owner, the backup never had it.
        let backup = alert.post.map(|_| alert.role.as_str());
        self.resolve_why(park, alert.at, backup)
    }

    /// The park the stale alert keyed `key` is about, while it is open.
    fn park_of_key(&self, key: &str) -> Result<Option<Park>, StoreError> {
        match topic_of(key) {
            Some(topic) => self.park_at(topic),
            None => Ok(None),
        }
    }

    /// End each open backup alert whose cause has ended, wherever it went.
    pub(super) fn settle_backup_alerts(&self, parks: &[Park]) -> Result<(), StoreError> {
        for key in self.open_alert_keys(AlertKind::StalePark)? {
            let Some(alert) = self.open_alert(&key)? else {
                continue;
            };
            let park = parks.iter().find(|park| Some(park.topic) == topic_of(&key));
            if self.backup_over(park, &alert)?.is_none() {
                continue;
            }
            // Decided again under the write lock.
            self.joined(|| {
                let park = self.park_of_key(&key)?;
                match self.backup_over(park.as_ref(), &alert)? {
                    Some(why) => self.end_backup_alert(&alert, &why),
                    None => Ok(()),
                }
            })?;
        }
        Ok(())
    }

    /// End `alert`: close the backup's topic, and clear the owner's card,
    /// unless it counts as the ticket's 24-hour alert, which
    /// [`Store::settle_day_alerts`] ends.
    fn end_backup_alert(&self, alert: &RoleAlert, why: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE role_alerts SET ended_at = ?2 WHERE id = ?1",
            params![alert.id, self.now().0],
        )?;
        if let Some(post) = alert.post {
            self.close_if_open(post, why)?;
        }
        match alert.owner {
            Some(card) if !self.counts_as_day_alert(card)? => self.clear_owner_card(card, why),
            _ => Ok(()),
        }
    }

    /// Clear the owner's card `card` when it is open, as a stale card is
    /// cleared; a batch card closes, once nothing else on it is open.
    fn clear_owner_card(&self, card: i64, why: &str) -> Result<(), StoreError> {
        let open = self.open_cards("")?;
        let Some((key, _)) = open.into_iter().find(|(_, root)| *root == card) else {
            return Ok(());
        };
        if !key.starts_with(BATCH_PREFIX) {
            self.resolve_card(&key, why)?;
        } else if self.owner_card_done(Some(card))?.is_some() {
            self.close_if_open(card, why)?;
        }
        Ok(())
    }

    /// Whether the owner's card `card` is an open 24-hour alert: one sent as
    /// that, or a stale card that counts as it.
    fn counts_as_day_alert(&self, card: i64) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM role_alerts
               WHERE kind = ?1 AND owner = ?2 AND ended_at IS NULL)",
            params![DAY_KIND, card],
            |row| row.get(0),
        )?)
    }

    /// Whether the owner's stale card `card`, keyed `key`, ends by a record
    /// of its own, not by the taker's clock: its role alert is open, or it
    /// counts as the 24-hour alert.
    pub(super) fn card_has_record(&self, key: &str, card: i64) -> Result<bool, StoreError> {
        Ok(self.open_alert(key)?.is_some() || self.counts_as_day_alert(card)?)
    }

    /// The opening of the owner's card of backup alert `alert`, once the
    /// backup has had it [`BACKUP_MINUTES`]. Its replies do not count.
    pub(in crate::store) fn stale_park_quiet(
        &self,
        alert: &RoleAlert,
    ) -> Result<Option<String>, StoreError> {
        let had = self.now().0 - alert.at;
        if had < BACKUP_MINUTES * 60_000 || self.backup_alert_over(alert.id)? {
            return Ok(None);
        }
        let opening = format!(
            "{} has had this for {} and has not acted on the ticket.",
            self.labels()?.start(&alert.role),
            duration_words(had)
        );
        Ok(Some(self.opening_about(&alert.role, opening)))
    }

    /// Whether alert `id` is a stale park's that the owner must not get now:
    /// its cause ended, its taker keeps failing, or the owner holds the
    /// ticket's 24-hour card.
    pub(in crate::store) fn backup_alert_over(&self, id: i64) -> Result<bool, StoreError> {
        let key: Option<String> = self
            .conn
            .query_row(
                "SELECT key FROM role_alerts WHERE id = ?1 AND kind = ?2",
                params![id, AlertKind::StalePark.word()],
                |row| row.get(0),
            )
            .optional()?;
        let Some(key) = key else {
            return Ok(false);
        };
        let Some(alert) = self.open_alert(&key)? else {
            return Ok(true);
        };
        let park = self.park_of_key(&key)?;
        if self.backup_over(park.as_ref(), &alert)?.is_some() || self.day_alert_open(&alert)? {
            return Ok(true);
        }
        match park {
            Some(park) => Ok(self.failing_alert(&park.taker)?.is_some()),
            None => Ok(true),
        }
    }

    /// Whether `alert` is a stale park's on a ticket whose 24-hour card is
    /// out.
    pub(in crate::store) fn day_alert_open(&self, alert: &RoleAlert) -> Result<bool, StoreError> {
        match alert.ticket {
            Some(ticket) if alert.kind == AlertKind::StalePark.word() => self.day_card_open(ticket),
            _ => Ok(false),
        }
    }

    fn day_card_open(&self, ticket: TicketId) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM role_alerts
               WHERE kind = ?1 AND ticket = ?2 AND ended_at IS NULL)",
            params![DAY_KIND, ticket.0],
            |row| row.get(0),
        )?)
    }

    /// Refuse a role's close of a stale park's alert that gives no reason.
    pub(in crate::store) fn check_reason_given(&self, root: &Post) -> Result<(), StoreError> {
        match self.alert_of_post(root.id)? {
            Some(alert)
                if alert.ended_at.is_none() && alert.kind == AlertKind::StalePark.word() =>
            {
                Err(StoreError::Board(format!(
                    "alert {} is a stale park's: closing it needs a reason: --text <why>",
                    root.id
                )))
            }
            _ => Ok(()),
        }
    }

    /// Whether `role` acted on the park of `ticket` at or after `since`, as
    /// D-1370-1 counts it: one of [`ACTIONS`], or a ruling. Any other record,
    /// a note, a post or a declared wait does not count.
    pub(in crate::store) fn acted_on_park(
        &self,
        ticket: TicketId,
        role: &str,
        since: i64,
    ) -> Result<bool, StoreError> {
        let acted = |event: &EventRow| ACTIONS.contains(&event.name.as_str());
        Ok(self.last_by(ticket, role, since, acted)?.is_some())
    }

    /// When `role` last wrote a record on `ticket` at or after `since`: any
    /// event it wrote (`by`), or a ruling it recorded. A note is a post and
    /// does not count. It moves the taker's stale clock.
    pub(super) fn last_record_by(
        &self,
        ticket: TicketId,
        role: &str,
        since: i64,
    ) -> Result<Option<i64>, StoreError> {
        self.last_by(ticket, role, since, |_| true)
    }

    /// When `role` last wrote an event on `ticket` that `counts`, or a
    /// ruling, at or after `since`.
    fn last_by(
        &self,
        ticket: TicketId,
        role: &str,
        since: i64,
        counts: impl Fn(&EventRow) -> bool,
    ) -> Result<Option<i64>, StoreError> {
        let event = self
            .events(ticket)?
            .into_iter()
            .filter(|event| event.at.0 >= since)
            .filter(|event| event.payload.get("by").and_then(|by| by.as_str()) == Some(role))
            .filter(|event| counts(event))
            .map(|event| event.at.0)
            .max();
        let ruling: Option<i64> = self.conn.query_row(
            "SELECT MAX(at) FROM decisions WHERE ticket_id = ?1 AND decided_by = ?2
               AND at >= ?3 AND post IS NULL AND retracted_at IS NULL",
            params![ticket.0, role, since],
            |row| row.get(0),
        )?;
        Ok(event.max(ruling))
    }

    /// What the taker's latest activation on this park declared, in words.
    pub(super) fn last_declared(&self, park: &Park, labels: &Labels) -> Result<String, StoreError> {
        let declared: Option<(String, Option<String>)> = self
            .conn
            .query_row(
                "SELECT declared, declared_on FROM activations
                 WHERE role = ?1 AND subject_kind = 'park' AND ticket = ?2 AND declared IS NOT NULL
                   AND queued_at >= (SELECT at FROM posts WHERE id = ?3)
                 ORDER BY id DESC LIMIT 1",
                params![park.taker, park.ticket.0, park.topic],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        Ok(match declared {
            None => "nothing".to_string(),
            Some((word, Some(on))) => format!("{word} on {}", labels.label(&on)),
            Some((word, None)) => word,
        })
    }

    /// The stop that began this stretch of `ticket` standing parked, as its
    /// sequence and time: the first since its last release, across moves and
    /// changes of reason.
    fn parked_from(&self, ticket: TicketId) -> Result<Option<(i64, i64)>, StoreError> {
        let events = self.events(ticket)?;
        let released = events
            .iter()
            .rposition(|event| crate::dispatcher::RELEASES.contains(&event.name.as_str()));
        Ok(events[released.map_or(0, |at| at + 1)..]
            .iter()
            .find(|event| stop_reason(&event.name, &event.payload).is_some())
            .map(|event| (event.seq, event.at.0)))
    }

    /// Why the open 24-hour card for `ticket`, sent at `sent` for the stretch
    /// keyed `key`, closes: its park moved or ended, the ticket is held, or a
    /// question to the owner is open on it. A ruling or a note leaves it.
    fn day_over(
        &self,
        ticket: TicketId,
        key: &str,
        sent: i64,
    ) -> Result<Option<&'static str>, StoreError> {
        let repo = self.ticket(ticket)?.repo;
        if self
            .split_config
            .as_ref()
            .and_then(|config| config.repos.get(&repo))
            .is_some_and(|repo| repo.access_only)
        {
            return Ok(Some("The repo is access_only."));
        }
        if self.ticket(ticket)?.state == TicketState::Closed {
            return Ok(Some("The ticket closed."));
        }
        let park = match self.open_park(ticket)? {
            Some(root) => self.park_at(root.id)?,
            None => None,
        };
        let Some(park) = park else {
            return Ok(Some("The park ended."));
        };
        let same = self
            .parked_from(ticket)?
            .is_some_and(|(seq, _)| day_key(ticket, seq) == key);
        if !same {
            return Ok(Some("The park ended."));
        }
        let moved = self
            .events(ticket)?
            .iter()
            .any(|event| event.name == PARK_MOVED && event.at.0 >= sent);
        Ok(if moved {
            Some("The park moved.")
        } else if self.is_held(ticket)? {
            Some("The ticket is held.")
        } else if let OwnerWait { open: true, .. } = self.owner_wait(&park)? {
            Some("A question to the owner is open on the ticket.")
        } else {
            None
        })
    }

    /// End each open 24-hour alert that is over, and clear its card. A stale
    /// card that counted as it goes with the stale alert it was sent for.
    fn settle_day_alerts(&self) -> Result<(), StoreError> {
        let open: Vec<(i64, String, i64, i64, i64)> = self
            .conn
            .prepare(
                "SELECT id, key, ticket, at, owner FROM role_alerts
                 WHERE kind = ?1 AND ended_at IS NULL ORDER BY id",
            )?
            .query_map([DAY_KIND], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            })?
            .collect::<Result<_, _>>()?;
        for (id, key, ticket, sent, card) in open {
            let ticket = TicketId(ticket);
            if self.day_over(ticket, &key, sent)?.is_none() {
                continue;
            }
            // Decided again under the write lock.
            self.joined(|| {
                let Some(why) = self.day_over(ticket, &key, sent)? else {
                    return Ok::<(), StoreError>(());
                };
                self.conn.execute(
                    "UPDATE role_alerts SET ended_at = ?2 WHERE id = ?1",
                    params![id, self.now().0],
                )?;
                for stale in self.open_alert_keys(AlertKind::StalePark)? {
                    if let Some(alert) = self.open_alert(&stale)?
                        && alert.ticket == Some(ticket)
                        && alert.owner == Some(card)
                    {
                        self.end_backup_alert(&alert, why)?;
                    }
                }
                self.clear_owner_card(card, why)
            })?;
        }
        Ok(())
    }

    /// Alert the owner of each ticket that has stood parked for 24 hours,
    /// once a stretch, whatever its taker declared. Returns the cards
    /// written.
    pub(super) fn alert_day_old_parks(&self, parks: &[Park]) -> Result<Vec<Post>, StoreError> {
        self.settle_day_alerts()?;
        let mut written = Vec::new();
        for park in parks {
            if self.day_due(park)?.is_none() {
                continue;
            }
            // Decided again under the write lock.
            written.extend(self.joined(|| {
                let Some(park) = self.park_at(park.topic)? else {
                    return Ok(None);
                };
                match self.day_due(&park)? {
                    Some((key, since)) => self.day_alert(&park, &key, since),
                    None => Ok(None),
                }
            })?);
        }
        Ok(written)
    }

    /// The key and start of `park`'s stretch, when its 24-hour alert is due.
    fn day_due(&self, park: &Park) -> Result<Option<(String, i64)>, StoreError> {
        let repo = self.ticket(park.ticket)?.repo;
        if self
            .split_config
            .as_ref()
            .and_then(|config| config.repos.get(&repo))
            .is_some_and(|repo| repo.access_only)
        {
            return Ok(None);
        }
        if park.taker == OWNER {
            return Ok(None);
        }
        let Some((seq, since)) = self.parked_from(park.ticket)? else {
            return Ok(None);
        };
        if self.now().0 - since < DAY_MS {
            return Ok(None);
        }
        let key = day_key(park.ticket, seq);
        let had: bool = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM role_alerts WHERE kind = ?1 AND key = ?2)",
            params![DAY_KIND, key],
            |row| row.get(0),
        )?;
        if had || self.is_held(park.ticket)? || self.owner_wait(park)?.open {
            return Ok(None);
        }
        // Counted already: no write lock to take.
        if let Some(alert) = self.failing_alert(&park.taker)?
            && self.alert_counts(alert.id, &park.ticket.to_string())?
        {
            return Ok(None);
        }
        Ok(Some((key, since)))
    }

    /// Write `park`'s 24-hour alert, or count it: on the failed-twice alert
    /// about its taker, or on the stale card the owner has open for it, which
    /// from then on closes only as a 24-hour alert does.
    fn day_alert(&self, park: &Park, key: &str, since: i64) -> Result<Option<Post>, StoreError> {
        if self.failing_alert(&park.taker)?.is_some() {
            self.count_quiet_park(park)?;
            return Ok(None);
        }
        let age = duration_words(self.now().0 - since);
        let labels = self.labels()?;
        let card = Card {
            first: format!("{} stopped for {age}", park.ticket),
            means: format!(
                "{} takes it and it is still parked.",
                labels.start(&park.taker)
            ),
            act: Vec::new(),
            controls: Vec::new(),
            evidence: vec![format!(
                "Reason: {}; {} last declared {}.",
                park.reason,
                labels.label(&park.taker),
                self.last_declared(park, &labels)?
            )],
            detail: Some(format!(
                "Ticket: {} ({})\n\n`yard park move {} --to <role> --why <text>` hands it on; \
                 `yard unpark {}` lets it continue.",
                self.ticket(park.ticket)?.title,
                park.ticket,
                park.ticket,
                park.ticket
            )),
            key: None,
        };
        let (owner, post) = match self.open_stale_card(park.ticket)? {
            Some((card_key, root)) => {
                let line = format!(
                    "{} has stood parked for {age}: this card counts as its 24-hour alert.",
                    park.ticket
                );
                self.note_card(&card_key, None, &line)?;
                (root, None)
            }
            None => {
                let post =
                    self.card_once(PostKind::Alert, OWNER, Some(park.ticket), key, card.clone())?;
                let Some(post) = post else {
                    return Ok(None);
                };
                (post.id, Some(post))
            }
        };
        self.conn.execute(
            "INSERT INTO role_alerts (kind, key, role, ticket, card, owner, at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                DAY_KIND,
                key,
                park.taker,
                park.ticket.0,
                serde_json::to_string(&card)?,
                owner,
                self.now().0
            ],
        )?;
        Ok(post)
    }

    /// The open stale card the owner has for `ticket`, one of its own or a
    /// batch that holds it, as its key and root.
    fn open_stale_card(&self, ticket: TicketId) -> Result<Option<(String, i64)>, StoreError> {
        for (key, root) in self.open_cards(STALE_PARK_PREFIX)? {
            if self.post(root)?.ticket == Some(ticket) {
                return Ok(Some((key, root)));
            }
        }
        for (key, root) in self.open_cards(BATCH_PREFIX)? {
            let holds: bool = self.conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM role_alerts
                   WHERE owner = ?1 AND kind = ?2 AND ticket = ?3 AND ended_at IS NULL)",
                params![root, AlertKind::StalePark.word(), ticket.0],
                |row| row.get(0),
            )?;
            if holds {
                return Ok(Some((key, root)));
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests;
