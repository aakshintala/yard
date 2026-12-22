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
use crate::store::cards::{Card, cap, duration_words};
use crate::store::parks::stop_reason;
use crate::store::posts::{OWNER, PostKind};
use crate::store::{Park, Post, Store, StoreError};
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
        if let Some(why) = self.resolve_why(park, alert.at)? {
            return Ok(Some(why));
        }
        // Sent straight to the owner, the backup never had it.
        if alert.post.is_none() {
            return Ok(None);
        }
        let acted = self.last_record_by(park.ticket, &alert.role, alert.at)?;
        Ok(acted.map(|_| format!("{} acted on the park.", cap(&alert.role))))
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

    /// End `alert`: close the backup's topic, and clear the owner's card as
    /// a stale card is cleared, or close a batch card that has nothing left.
    fn end_backup_alert(&self, alert: &RoleAlert, why: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE role_alerts SET ended_at = ?2 WHERE id = ?1",
            params![alert.id, self.now().0],
        )?;
        if let Some(post) = alert.post {
            self.close_if_open(post, why)?;
        }
        if self.resolve_card(&alert.key, why)?.is_none()
            && let Some(card) = self.owner_card_done(alert.owner)?
            && self
                .open_cards(BATCH_PREFIX)?
                .iter()
                .any(|(_, id)| *id == card)
        {
            self.close_if_open(card, why)?;
        }
        Ok(())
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
        Ok(Some(format!(
            "{} has had this for {} and has not acted on the ticket.",
            cap(&alert.role),
            duration_words(had)
        )))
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

    /// When `role` last wrote a record on `ticket` at or after `since`: an
    /// event it wrote (`by`), or a ruling it recorded. A note is a post and
    /// does not count.
    pub(super) fn last_record_by(
        &self,
        ticket: TicketId,
        role: &str,
        since: i64,
    ) -> Result<Option<i64>, StoreError> {
        let event = self
            .events(ticket)?
            .into_iter()
            .filter(|event| event.at.0 >= since)
            .filter(|event| event.payload.get("by").and_then(|by| by.as_str()) == Some(role))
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
    pub(super) fn last_declared(&self, park: &Park) -> Result<String, StoreError> {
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
            Some((word, Some(on))) => format!("{word} on {on}"),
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
            .any(|event| event.name == "park.moved" && event.at.0 >= sent);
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

    fn settle_day_alerts(&self) -> Result<(), StoreError> {
        let open: Vec<(i64, String, i64, i64)> = self
            .conn
            .prepare(
                "SELECT id, key, ticket, at FROM role_alerts
                 WHERE kind = ?1 AND ended_at IS NULL ORDER BY id",
            )?
            .query_map([DAY_KIND], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })?
            .collect::<Result<_, _>>()?;
        for (id, key, ticket, sent) in open {
            self.joined(|| {
                let Some(why) = self.day_over(TicketId(ticket), &key, sent)? else {
                    return Ok::<(), StoreError>(());
                };
                self.conn.execute(
                    "UPDATE role_alerts SET ended_at = ?2 WHERE id = ?1",
                    params![id, self.now().0],
                )?;
                self.resolve_card(&key, why)?;
                Ok(())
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
    /// about its taker, or on the stale card the owner has open for it.
    fn day_alert(&self, park: &Park, key: &str, since: i64) -> Result<Option<Post>, StoreError> {
        if self.failing_alert(&park.taker)?.is_some() {
            self.count_quiet_park(park)?;
            return Ok(None);
        }
        let age = duration_words(self.now().0 - since);
        let card = Card {
            first: format!("{} stopped for {age}", park.ticket),
            means: format!("{} takes it and it is still parked.", cap(&park.taker)),
            act: Vec::new(),
            controls: Vec::new(),
            evidence: vec![format!(
                "Reason: {}; {} last declared {}.",
                park.reason,
                park.taker,
                self.last_declared(park)?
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
        let (owner, post, ended) = match self.open_stale_card(park.ticket)? {
            Some((card_key, root)) => {
                let line = format!(
                    "{} has stood parked for {age}: this card counts as its 24-hour alert.",
                    park.ticket
                );
                self.note_card(&card_key, None, &line)?;
                (root, None, Some(self.now().0))
            }
            None => {
                let post =
                    self.card_once(PostKind::Alert, OWNER, Some(park.ticket), key, card.clone())?;
                let Some(post) = post else {
                    return Ok(None);
                };
                (post.id, Some(post), None)
            }
        };
        self.conn.execute(
            "INSERT INTO role_alerts (kind, key, role, ticket, card, owner, at, ended_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                DAY_KIND,
                key,
                park.taker,
                park.ticket.0,
                serde_json::to_string(&card)?,
                owner,
                self.now().0,
                ended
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
