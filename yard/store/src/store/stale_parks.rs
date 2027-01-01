//! A park nobody acts on reaches the owner (`docs/design/parks.md`,
//! section 4; ticket P3).
//!
//! The clock of a park starts when its notice is sent, so a `park.moved`,
//! which sends a new notice to the new taker, starts a fresh clock and
//! allows a fresh alert (D-149-1). It restarts at each action of the taker
//! on the park: an event on the ticket the taker wrote (`by`) since the
//! notice, or a post in a park thread of old. A park opens no thread
//! (t-697), so measuring actions, not posts, is what keeps the rule.
//!
//! While a failed-twice alert about the taker is open, its parks raise no
//! alert: a park that would have gone stale is counted on that alert, and
//! each clock restarts when the alert ends (t-1369).
//!
//! While a question or post to the owner on the park's ticket is open, the
//! owner holds the next move: no alert, and an alert already open is
//! resolved. When it is answered or withdrawn the clock restarts from that
//! moment (t-1229, D-1229-1).
//!
//! The alert goes first to the taker's backup, and a park that stands 24
//! hours reaches the owner whatever a role says: `backup` (t-1370).

mod backup;
mod reminder;

use rusqlite::{OptionalExtension, params};

use super::cards::{Card, duration_words, key_line};
use super::posts::{OWNER, PostKind, answered_by};
use super::{Park, Post, Store, StoreError, TicketState};

/// The key of the owner's alert for the park whose topic is `topic`: one
/// per topic, so one per taker.
pub fn stale_park_key(topic: i64) -> String {
    format!("{STALE_PARK_PREFIX}{topic}")
}

/// The key of the alert for the park at `topic` whose clock restarted at
/// `ended`, when a wait on the owner or the taker's failed-twice alert
/// ended: a fresh key, so the once-per-key rule allows one alert for the
/// restarted clock (D-1229-1, t-1369).
fn stale_park_round_key(topic: i64, ended: Option<i64>) -> String {
    match ended {
        None => stale_park_key(topic),
        Some(at) => format!("{} after {at}", stale_park_key(topic)),
    }
}

const STALE_PARK_PREFIX: &str = "park stale ";

/// What the questions and posts to the owner on a park's ticket hold:
/// whether one is open, and when the latest closed one ended.
struct OwnerWait {
    open: bool,
    ended: Option<i64>,
}

struct DeclaredParkWait {
    on: String,
    ended: i64,
}

struct RawDeclaredParkWait {
    on: Option<String>,
    ended: Option<i64>,
    declared: Option<String>,
    reason: Option<String>,
}

struct StaleParkStatus {
    there: bool,
    quiet_ms: i64,
    ended: Option<i64>,
    declared_wait: Option<DeclaredParkWait>,
}

impl Store {
    /// Alert the taker's backup, or the owner when it has none there, of each
    /// park whose taker has not acted on it for `stale_hours`, or for
    /// `absent_minutes` while the taker has no running activation and no
    /// connected `yard wait`. A park the owner takes is skipped: it is
    /// already the owner's (D-149-1). One alert per park topic, never
    /// repeated. Then the 24-hour alerts. Returns the alerts written.
    ///
    /// First it resolves each open alert whose cause has ended: its park
    /// was unparked, moved or settled, its ticket closed, or its taker acted
    /// on it since the alert. It looks at open alerts, not at transitions,
    /// so alerts left open before this pass existed are resolved too.
    pub fn alert_stale_parks(
        &self,
        stale_hours: u32,
        absent_minutes: u32,
    ) -> Result<Vec<Post>, StoreError> {
        // One scan of every park a tick, read outside any write transaction:
        // a scan per park under the write lock starved every other writer
        // once the parks numbered in the thousands (t-942).
        let parks = self.parks()?;
        // Before the owner's cards: ending a backup's alert also takes its
        // card.
        self.settle_backup_alerts(&parks)?;
        for (key, root) in self.open_cards(STALE_PARK_PREFIX)? {
            let Some(topic) = key
                .strip_prefix(STALE_PARK_PREFIX)
                .and_then(|n| n.split(' ').next())
                .and_then(|n| n.parse::<i64>().ok())
            else {
                continue;
            };
            if self.card_has_record(&key, root)? {
                continue;
            }
            let open = parks.iter().find(|park| park.topic == topic);
            if let Some(park) = open
                && self
                    .resolve_why(park, self.post(root)?.at.0, None)?
                    .is_none()
            {
                continue;
            }
            self.joined(|| self.resolve_if_ended(&key, root, topic))?;
        }
        let sent = self.stale_alerts_sent()?;
        let mut written = Vec::new();
        for park in &parks {
            let Some(status) = self.stale(park, stale_hours, absent_minutes)? else {
                continue;
            };
            let ended = status.ended;
            let key = stale_park_round_key(park.topic, ended);
            let alerted = sent.iter().any(|(detail, body)| {
                let line = key_line(&key);
                detail
                    .as_deref()
                    .is_some_and(|detail| detail == line || detail.ends_with(&format!("\n{line}")))
                    || body.contains(&key)
            });
            if alerted || self.backup_alerted(&key)? {
                continue;
            }
            // A park stale by the scan is decided again and written in one
            // transaction that takes the write lock first, reading only that
            // park, so a taker's post, unpark or move cannot land between the
            // reads and the alert.
            // Read first: a park counted already takes no write lock.
            if let Some(alert) = self.failing_alert(&park.taker)?
                && self.alert_counts(alert.id, &park.ticket.to_string())?
            {
                continue;
            }
            let alert =
                self.joined(|| self.alert_if_stale(park.topic, stale_hours, absent_minutes))?;
            written.extend(alert);
        }
        self.remind_waiting_roles(&parks)?;
        written.extend(self.alert_day_old_parks(&parks)?);
        Ok(written)
    }

    /// Resolve the stale alert `root`, keyed `key`, for the park whose topic
    /// is `topic`, when that park is no longer open, its ticket is closed, or
    /// its taker acted after the alert. The clearing line goes on the
    /// alert's thread as an `event` and takes the alert out of Needs you; the
    /// thread stays open, so a reply still reaches the taker (console-api.md,
    /// "When it ends": resolving closes nothing). Run inside one
    /// transaction.
    fn resolve_if_ended(&self, key: &str, root: i64, topic: i64) -> Result<(), StoreError> {
        let why = match self.park_at(topic)? {
            None => Some("The park ended.".to_string()),
            Some(park) => self.resolve_why(&park, self.post(root)?.at.0, None)?,
        };
        if let Some(why) = why {
            self.resolve_card(key, &why)?;
        }
        Ok(())
    }

    /// Why the stale alert sent at `alerted` for the open `park` has ended:
    /// its ticket closed or its taker acted after the alert; `None` while it
    /// stands. An alert that went to `backup` first ends by an action of the
    /// taker or the backup as D-1370-1 counts it ([`Store::acted_on_park`]);
    /// any other, when the taker's clock restarted.
    /// Roles are marked ([`super::Labels::marks`]): the line is worded for
    /// each thread it is written in.
    fn resolve_why(
        &self,
        park: &Park,
        alerted: i64,
        backup: Option<&str>,
    ) -> Result<Option<String>, StoreError> {
        let marks = super::Labels::marks();
        let ticket = self.ticket(park.ticket)?;
        if self.repo_access_only(&ticket.repo) {
            return Ok(Some("The repo is access_only.".to_string()));
        }
        if ticket.state == TicketState::Closed {
            return Ok(Some("The ticket closed.".to_string()));
        }
        if self.is_held(park.ticket)? {
            return Ok(Some("The ticket is held.".to_string()));
        }
        // `>=`: an alert is written only once the taker has been quiet for at
        // least a minute, so any action at the alert's own millisecond came
        // after it, and timestamps do not order two writes inside one
        // millisecond.
        let wait = self.owner_wait(park)?;
        if wait.open {
            return Ok(Some(format!(
                "{} waits on the owner's answer on the ticket.",
                marks.start(&park.taker)
            )));
        }
        if let Some(backup) = backup {
            for role in [park.taker.as_str(), backup] {
                if self.acted_on_park(park.ticket, role, alerted)? {
                    return Ok(Some(format!("{} acted on the park.", marks.start(role))));
                }
            }
            // The owner held the move for a while between two passes.
            if wait.ended.is_some_and(|ended| ended >= alerted) {
                return Ok(Some(
                    "A wait on the owner ended, so the park's clock restarted.".to_string(),
                ));
            }
        } else {
            let declared_wait = self.declared_park_wait(park)?;
            if self.clock_start(park, &wait, declared_wait.as_ref())? >= alerted {
                return Ok(Some(format!(
                    "{} acted on the park.",
                    marks.start(&park.taker)
                )));
            }
        }
        // The clock restarted: the park alerts again after its full limit.
        Ok(self
            .failing_ended(&park.taker)?
            .is_some_and(|ended| ended >= alerted)
            .then(|| {
                format!(
                    "The alert that {} kept failing ended, so the park's clock restarted.",
                    marks.start(&park.taker)
                )
            }))
    }

    /// The alert for the park whose topic is `topic`, if it is still open
    /// with the taker it had and is stale. Run inside one transaction.
    fn alert_if_stale(
        &self,
        topic: i64,
        stale_hours: u32,
        absent_minutes: u32,
    ) -> Result<Option<Post>, StoreError> {
        let Some(park) = self.park_at(topic)? else {
            return Ok(None);
        };
        match self.stale(&park, stale_hours, absent_minutes)? {
            Some(_) if self.failing_alert(&park.taker)?.is_some() => {
                self.count_quiet_park(&park)?;
                Ok(None)
            }
            Some(status) => self.stale_park_alert(
                &park,
                status.there,
                status.quiet_ms,
                status.ended,
                status.declared_wait.as_ref(),
            ),
            None => Ok(None),
        }
    }

    /// Count `park` on the open failed-twice alert about its taker, once.
    fn count_quiet_park(&self, park: &Park) -> Result<(), StoreError> {
        let Some(alert) = self.failing_alert(&park.taker)? else {
            return Ok(());
        };
        let work = park.ticket.to_string();
        if self.alert_counts(alert.id, &work)? {
            return Ok(());
        }
        let line = format!("Also waiting: the park on {work}, not alerted on its own.");
        self.add_failed_work(&alert, &work, &line)
    }

    /// Whether `park` is stale: not the owner's, its ticket open, no
    /// question or post to the owner open on its ticket, and its taker quiet
    /// past the limit. Gives whether the taker is there and how
    /// long it has been quiet.
    fn stale(
        &self,
        park: &Park,
        stale_hours: u32,
        absent_minutes: u32,
    ) -> Result<Option<StaleParkStatus>, StoreError> {
        let ticket = self.ticket(park.ticket)?;
        if self.repo_access_only(&ticket.repo) {
            return Ok(None);
        }
        if park.taker == OWNER
            || ticket.state == TicketState::Closed
            || self.is_held(park.ticket)?
        {
            return Ok(None);
        }
        // The clock waits for a stop's `--until` to end.
        if self.pending_until(park.ticket)?.is_some() {
            return Ok(None);
        }
        let wait = self.owner_wait(park)?;
        if wait.open {
            return Ok(None);
        }
        let declared_wait = self.declared_park_wait(park)?;
        let running = self
            .running_activations()?
            .into_iter()
            .any(|activation| activation.role == park.taker);
        let now = self.now().0;
        // A taker that stopped the ticket itself started no run for it, so it
        // is not judged absent.
        let own_stop = self.own_stopper(park.ticket)?.as_deref() == Some(park.taker.as_str());
        let there =
            own_stop || running || self.connected(&park.taker, None)? || declared_wait.is_some();
        let limit_ms = match there {
            true => i64::from(stale_hours) * 3_600_000,
            false => i64::from(absent_minutes) * 60_000,
        };
        let started = self.clock_start(park, &wait, declared_wait.as_ref())?;
        let started = self
            .until_never_at(park.ticket)?
            .map_or(started, |ended| ended.max(started));
        let failing_ended = self.failing_ended(&park.taker)?;
        let started = failing_ended.map_or(started, |ended| ended.max(started));
        let quiet_ms = now - started;
        Ok((quiet_ms >= limit_ms).then_some(StaleParkStatus {
            there,
            quiet_ms,
            ended: wait.ended.max(failing_ended),
            declared_wait,
        }))
    }

    /// The detail and body of every stale-park alert ever written, read once
    /// a pass, so a park alerted already is passed over without a write
    /// transaction. `card_once` decides again, by the same rule, inside it.
    fn stale_alerts_sent(&self) -> Result<Vec<(Option<String>, String)>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT detail, body FROM posts
             WHERE sender = 'yardd' AND addressee = ?1 AND kind = 'alert'
               AND (instr(detail, ?2) > 0 OR instr(body, ?2) > 0)",
        )?;
        let rows = statement.query_map(params![OWNER, STALE_PARK_PREFIX], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// When the taker last acted on `park`: the latest of the topic's
    /// opening, the taker's last post in it, and the taker's last event or
    /// ruling on the ticket since the topic opened.
    fn last_taker_action(&self, park: &Park) -> Result<i64, StoreError> {
        let (opened, posted): (i64, Option<i64>) = self.conn.query_row(
            "SELECT r.at, (SELECT MAX(c.at) FROM posts c WHERE c.topic = r.id AND c.sender = ?2)
             FROM posts r WHERE r.id = ?1",
            params![park.topic, park.taker],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let acted = self.last_record_by(park.ticket, &park.taker, opened)?;
        Ok(posted.into_iter().chain(acted).fold(opened, i64::max))
    }

    fn declared_park_wait(&self, park: &Park) -> Result<Option<DeclaredParkWait>, StoreError> {
        let latest: Option<RawDeclaredParkWait> = self
            .conn
            .query_row(
                "SELECT declared_on, ended_at, declared, end_reason FROM activations
                 WHERE role = ?1 AND subject_kind = 'park' AND ticket = ?2
                   AND state = 'ended' AND queued_at >= (SELECT at FROM posts WHERE id = ?3)
                 ORDER BY id DESC LIMIT 1",
                params![park.taker, park.ticket.0, park.topic],
                |row| {
                    Ok(RawDeclaredParkWait {
                        on: row.get(0)?,
                        ended: row.get(1)?,
                        declared: row.get(2)?,
                        reason: row.get(3)?,
                    })
                },
            )
            .optional()?;
        Ok(latest.and_then(|wait| {
            match (
                wait.on,
                wait.ended,
                wait.declared.as_deref(),
                wait.reason.as_deref(),
            ) {
                (Some(on), Some(ended), Some("waiting"), Some("waiting")) => {
                    Some(DeclaredParkWait { on, ended })
                }
                _ => None,
            }
        }))
    }

    /// When the park's clock last started: the taker's last action, or the
    /// latest end of a wait on the owner or a declared park wait.
    fn clock_start(
        &self,
        park: &Park,
        wait: &OwnerWait,
        declared_wait: Option<&DeclaredParkWait>,
    ) -> Result<i64, StoreError> {
        let acted = self.last_taker_action(park)?;
        Ok(wait
            .ended
            .into_iter()
            .chain(declared_wait.map(|wait| wait.ended))
            .fold(acted, i64::max))
    }

    /// The questions and posts a role sent the owner on the park's ticket:
    /// whether one is still open, and when the latest closed one ended. A
    /// question ends when it is answered, a post when the owner writes after
    /// it in its topic, and either when its topic is settled (answered or
    /// withdrawn by `yardd`'s resolution). Each is read once a pass.
    fn owner_wait(&self, park: &Park) -> Result<OwnerWait, StoreError> {
        let sent: Vec<i64> = self
            .conn
            .prepare(
                "SELECT id FROM posts
                 WHERE (ticket = ?1 OR topic = ?4 OR topic = ?5 OR id = ?5) AND addressee = ?2
                   AND sender NOT IN (?2, ?3) AND kind IN ('question', 'post')
                 ORDER BY id",
            )?
            .query_map(
                params![
                    park.ticket.0,
                    OWNER,
                    super::commitments::YARDD,
                    park.topic,
                    self.filing_topic(park.ticket)?
                ],
                |row| row.get(0),
            )?
            .collect::<Result<_, _>>()?;
        let mut wait = OwnerWait {
            open: false,
            ended: None,
        };
        for id in sent {
            let topic = self.topic(id)?;
            let Some(post) = std::iter::once(&topic.root)
                .chain(&topic.replies)
                .find(|post| post.id == id)
            else {
                continue;
            };
            let ended = std::iter::once(&topic.root)
                .chain(&topic.replies)
                .filter(|later| later.id > id)
                .find(|later| match post.kind {
                    PostKind::Question => {
                        (later.kind == PostKind::Answer
                            && answered_by(later, &topic.root, &topic.replies) == id)
                            || topic.settles_alone(later, post)
                    }
                    _ => later.sender == OWNER && later.kind != PostKind::Event,
                })
                // What settled the thread ended this too, unless the thread
                // is open again and the question in it still waits.
                .or(topic.settled_by.as_ref().filter(|end| {
                    !topic.open || (end.id > id && topic.owed(OWNER).all(|owed| owed.id != id))
                }))
                .map(|end| end.at.0);
            match ended {
                Some(at) => wait.ended = Some(wait.ended.map_or(at, |was: i64| was.max(at))),
                None => wait.open = true,
            }
        }
        Ok(wait)
    }

    /// The topic the park's ticket was filed from: the topic, or the topic
    /// of the post, that the filing activation had as its subject
    /// (console-api.md, `refs[]`). `None` when it was filed from none.
    pub(super) fn filing_topic(
        &self,
        ticket: crate::values::ids::TicketId,
    ) -> Result<Option<i64>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT COALESCE(p.topic, p.id) FROM tickets t
                 JOIN activations a ON a.id = t.activation
                 JOIN posts p ON p.id = CAST(a.subject_id AS INTEGER)
                 WHERE t.id = ?1 AND a.subject_kind IN ('topic', 'post')",
                [ticket.0],
                |row| row.get(0),
            )
            .optional()?)
    }

    fn stale_park_alert(
        &self,
        park: &Park,
        there: bool,
        quiet_ms: i64,
        ended: Option<i64>,
        declared_wait: Option<&DeclaredParkWait>,
    ) -> Result<Option<Post>, StoreError> {
        let ticket = self.ticket(park.ticket)?;
        let age = duration_words(self.now().0 - park.since.0);
        let quiet = duration_words(quiet_ms);
        let labels = super::Labels::marks();
        let taker = labels.start(&park.taker);
        let means = if let Some(wait) = declared_wait {
            format!(
                "{taker} is waiting on {} and has not acted on it for {quiet}.",
                labels.label(&wait.on)
            )
        } else {
            match there {
                true => format!("{taker} has not acted on it for {quiet}."),
                false => format!(
                    "{taker} has not acted on it for {quiet} and is not running: no activation, \
                     no `yard wait`."
                ),
            }
        };
        let card = Card {
            first: super::cards::first_line(&[
                super::cards::words(format!("{} stopped for {age}; ", park.ticket)),
                super::cards::fill(labels.label(&park.taker)),
                super::cards::words(match declared_wait {
                    Some(wait) => format!(" is waiting on {}", labels.label(&wait.on)),
                    None => " has not acted".to_string(),
                }),
            ]),
            means,
            act: Vec::new(),
            controls: Vec::new(),
            evidence: vec![format!(
                "Reason: {}; {} last declared {}.",
                park.reason,
                labels.label(&park.taker),
                self.last_declared(park, &labels)?
            )],
            detail: Some(format!(
                "Ticket: {} ({})\n\nThe park's topic is post {}. `yard park move {} --to <role> \
                 --why <text>` hands it on; `yard unpark {}` lets it continue.",
                ticket.title, park.ticket, park.topic, park.ticket, park.ticket
            )),
            key: None,
        };
        self.raise_stale_park(park, stale_park_round_key(park.topic, ended), card)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use serde_json::json;

    use crate::store::alerts::{AlertKind, Raise};
    use crate::store::cards::Card;
    use crate::store::testing::{store, ticket};
    use crate::store::{NewPost, OWNER, PostKind, Store};
    use crate::values::ids::TicketId;

    const HOUR: Duration = Duration::from_secs(3_600);
    const MINUTE: Duration = Duration::from_secs(60);

    /// A `ci_failed` park, which flywheel takes by default. Returns the
    /// ticket and its park topic.
    fn parked(store: &Store) -> (TicketId, i64) {
        let id = ticket(store, "Fix the socket path", &[]).id;
        let payload = json!({"step": "check", "reason": "ci_failed", "seen": "red", "logs": []});
        store.append_event(id, "parked", &payload).unwrap();
        (id, store.open_park(id).unwrap().unwrap().id)
    }

    fn alerts(store: &Store) -> Vec<String> {
        store
            .alert_stale_parks(4, 30)
            .unwrap()
            .into_iter()
            .map(|post| post.body)
            .collect()
    }

    /// An open failed-twice alert about flywheel, held by switchyard and
    /// raised for `work`. Gives its post and its id.
    fn failing(store: &Store, work: &str) -> (i64, i64) {
        store.waiter_opened("switchyard", None).unwrap();
        let post = store
            .raise_alert(Raise {
                kind: AlertKind::ActivationFailed,
                key: "activation-failed flywheel post:1".to_string(),
                card: Card {
                    first: "Flywheel failed twice".to_string(),
                    means: "One post waits.".to_string(),
                    act: vec!["Look at it.".to_string()],
                    controls: Vec::new(),
                    evidence: Vec::new(),
                    detail: None,
                    key: None,
                },
                ticket: None,
                subject: None,
                away: None,
            })
            .unwrap()
            .unwrap()
            .id;
        let id = store.alert_of_post(post).unwrap().unwrap().id;
        store.count_first_work(id, work).unwrap();
        (post, id)
    }

    #[test]
    fn a_failing_takers_parks_are_counted_and_their_clocks_restart_after_it() {
        let (store, clock) = store();
        store.waiter_opened("flywheel", None).unwrap();
        let (alert, id) = failing(&store, "thread 1");
        parked(&store);
        parked(&store);
        clock.advance(HOUR * 5);
        assert!(alerts(&store).is_empty());
        assert!(alerts(&store).is_empty());
        assert_eq!(store.alert_work_count(id).unwrap(), 3);
        assert_eq!(store.topic(alert).unwrap().replies.len(), 2);
        store.end_failing("flywheel").unwrap();
        assert!(alerts(&store).is_empty(), "the clocks restarted");
        clock.advance(HOUR * 3 + MINUTE * 59);
        assert!(alerts(&store).is_empty());
        clock.advance(MINUTE);
        assert_eq!(alerts(&store).len(), 2);
    }

    #[test]
    fn a_ticket_that_failed_twice_is_not_counted_again_when_its_park_goes_stale() {
        let (store, clock) = store();
        store.waiter_opened("flywheel", None).unwrap();
        let (ticket, _) = parked(&store);
        let (alert, id) = failing(&store, &ticket.to_string());
        clock.advance(HOUR * 5);
        assert!(alerts(&store).is_empty());
        assert_eq!(store.alert_work_count(id).unwrap(), 1);
        assert!(store.topic(alert).unwrap().replies.is_empty());
        // Another ticket's park, stale at the same time, does join.
        parked(&store);
        clock.advance(HOUR * 5);
        assert!(alerts(&store).is_empty());
        assert_eq!(store.alert_work_count(id).unwrap(), 2);
        assert_eq!(store.topic(alert).unwrap().replies.len(), 1);
    }

    #[test]
    fn a_park_alerted_before_its_taker_failed_alerts_again_a_full_limit_after() {
        let (store, clock) = store();
        store.waiter_opened("flywheel", None).unwrap();
        let (_, topic) = parked(&store);
        clock.advance(HOUR * 4);
        assert_eq!(alerts(&store).len(), 1);
        clock.advance(HOUR);
        failing(&store, "thread 1");
        clock.advance(HOUR);
        assert!(alerts(&store).is_empty());
        store.end_failing("flywheel").unwrap();
        assert!(alerts(&store).is_empty());
        assert!(
            clearing_line(&store, topic).contains("the park's clock restarted"),
            "the first alert is resolved"
        );
        clock.advance(HOUR * 3 + MINUTE * 59);
        assert!(alerts(&store).is_empty());
        clock.advance(MINUTE);
        assert_eq!(alerts(&store).len(), 1);
        clock.advance(HOUR * 9);
        assert!(alerts(&store).is_empty(), "once for the restarted clock");
    }

    #[test]
    fn a_park_with_a_connected_taker_alerts_the_owner_once_at_four_hours() {
        let (store, clock) = store();
        let (id, _) = parked(&store);
        store.waiter_opened("flywheel", None).unwrap();
        clock.advance(HOUR * 3 + MINUTE * 59);
        assert!(alerts(&store).is_empty(), "connected: not before 4 hours");
        clock.advance(MINUTE);
        let written = store.alert_stale_parks(4, 30).unwrap();
        assert_eq!(written.len(), 1);
        let alert = &written[0];
        assert_eq!(alert.kind, PostKind::Alert);
        assert_eq!(alert.addressee, OWNER);
        assert_eq!(alert.ticket, Some(id));
        let detail = alert.detail.clone().unwrap_or_default();
        for part in ["t-1", "ci_failed", "flywheel", "4 hours"] {
            assert!(alert.body.contains(part), "{part} in {}", alert.body);
        }
        // The headline names the id; the title waits in the detail.
        assert!(
            !alert.body.contains("Fix the socket path"),
            "{}",
            alert.body
        );
        assert!(
            detail.contains("Ticket: Fix the socket path (t-1)"),
            "{detail}"
        );
        assert!(detail.contains("yard unpark t-1"), "{detail}");
        crate::store::cards::tests::assert_budget("stale park", &alert.body);
        clock.advance(HOUR * 4);
        assert!(alerts(&store).is_empty(), "none again at 8 hours");
    }

    /// A park thread of old stays usable (t-697): the taker's post in it
    /// restarts the clock.
    #[test]
    fn a_post_from_the_taker_in_an_old_park_thread_restarts_the_clock() {
        let (store, clock) = store();
        let (id, _) = parked(&store);
        let topic = store
            .old_park_thread(id, "flywheel", &[], "parked")
            .unwrap();
        store.waiter_opened("flywheel", None).unwrap();
        clock.advance(HOUR * 3);
        store
            .new_post(&NewPost {
                sender: "flywheel".into(),
                addressee: None,
                kind: PostKind::Post,
                ticket: Some(id),
                reply_to: Some(topic),
                body: "looking at the log".into(),
            })
            .unwrap();
        clock.advance(HOUR);
        assert!(alerts(&store).is_empty(), "the taker posted at 3 hours");
        clock.advance(HOUR * 3);
        assert_eq!(alerts(&store).len(), 1, "4 hours after its post");
    }

    #[test]
    fn declared_wait_on_another_role_is_not_absent() {
        let (store, clock) = store();
        let (id, _) = parked(&store);
        store.conn.execute(
            "INSERT INTO activations (role, subject_kind, subject_id, ticket, state, queued_at, started_at, ended_at, end_reason, declared, declared_on, declared_why, declared_at, started_by)
             VALUES ('flywheel', 'park', ?1, ?2, 'ended', ?3, ?3, ?3, 'waiting', 'waiting', 'switchyard', 'awaiting a decision', ?3, 'yardd')",
            rusqlite::params![store.events(id).unwrap().iter().find(|event| event.name == "parked").unwrap().seq.to_string(), id.0, store.now().0],
        ).unwrap();
        // The backup is there, so the text is about the taker alone.
        store.waiter_opened("surveyor", None).unwrap();
        clock.advance(MINUTE * 30);
        let written = alerts(&store);
        assert!(
            written.is_empty(),
            "declared waiting should not be absent: {written:?}"
        );
        clock.advance(HOUR * 3 + MINUTE * 30);
        let written = alerts(&store);
        assert_eq!(written.len(), 1);
        assert!(
            written[0].contains("waiting on switchyard"),
            "{}",
            written[0]
        );
        assert!(!written[0].contains("not running"), "{}", written[0]);
    }

    #[test]
    fn later_failed_activation_with_null_declaration_is_absent() {
        let (store, clock) = store();
        let (id, _) = parked(&store);
        let seq = store
            .events(id)
            .unwrap()
            .iter()
            .find(|event| event.name == "parked")
            .unwrap()
            .seq;
        let at = store.now().0;
        store.conn.execute(
            "INSERT INTO activations (role, subject_kind, subject_id, ticket, state, queued_at, started_at, ended_at, end_reason, declared, declared_on, started_by)
             VALUES ('flywheel', 'park', ?1, ?2, 'ended', ?3, ?3, ?3, 'waiting', 'waiting', 'switchyard', 'yardd')",
            rusqlite::params![seq.to_string(), id.0, at],
        ).unwrap();
        store.conn.execute(
            "INSERT INTO activations (role, subject_kind, subject_id, ticket, state, queued_at, started_at, ended_at, end_reason, started_by)
             VALUES ('flywheel', 'park', ?1, ?2, 'ended', ?3, ?3, ?3, 'failed', 'yardd')",
            rusqlite::params![seq.to_string(), id.0, at + 1],
        ).unwrap();
        clock.advance(MINUTE * 30);
        let written = alerts(&store);
        assert_eq!(written.len(), 1);
        assert!(
            written[0].contains("no activation, no `yard wait`"),
            "{}",
            written[0]
        );
    }

    #[test]
    fn a_taker_with_no_waiter_is_reported_after_thirty_minutes() {
        let (store, clock) = store();
        parked(&store);
        clock.advance(MINUTE * 29);
        assert!(alerts(&store).is_empty());
        clock.advance(MINUTE);
        let written = alerts(&store);
        assert_eq!(written.len(), 1);
        assert!(
            written[0].contains("no activation, no `yard wait`"),
            "{}",
            written[0]
        );
    }

    #[test]
    fn a_connected_taker_is_not_reported_at_thirty_minutes() {
        let (store, clock) = store();
        parked(&store);
        let wait = store.waiter_opened("flywheel", None).unwrap();
        clock.advance(MINUTE * 31);
        assert!(alerts(&store).is_empty(), "an open wait");
        // A wait that returned counts for 60 seconds after, then not.
        store.waiter_closed(wait).unwrap();
        clock.advance(MINUTE / 2);
        assert!(alerts(&store).is_empty(), "within the grace");
        clock.advance(MINUTE);
        assert_eq!(alerts(&store).len(), 1, "gone past the grace");
    }

    #[test]
    fn a_taker_with_a_running_activation_is_not_reported_at_thirty_minutes() {
        let (store, clock) = store();
        parked(&store);
        store
            .conn
            .execute(
                "INSERT INTO activations (role, subject_kind, state, queued_at, started_by)
                 VALUES ('flywheel', 'improve', 'running', 0, 'yardd')",
                [],
            )
            .unwrap();
        clock.advance(MINUTE * 31);
        assert!(alerts(&store).is_empty(), "a running activation");
        clock.advance(HOUR * 4);
        assert_eq!(alerts(&store).len(), 1, "4 hours with no action");
    }

    #[test]
    fn a_moved_park_starts_a_fresh_clock_and_may_alert_again() {
        let (store, clock) = store();
        let (id, _) = parked(&store);
        clock.advance(MINUTE * 30);
        assert_eq!(alerts(&store).len(), 1, "flywheel is not there");
        store
            .move_park(id, "surveyor", "flywheel", Some("a judgement"), || Ok(()))
            .unwrap();
        clock.advance(MINUTE * 29);
        assert!(alerts(&store).is_empty(), "the move restarted the clock");
        clock.advance(MINUTE);
        let written = alerts(&store);
        assert_eq!(written.len(), 1, "the new taker sat on it too");
        assert!(written[0].contains("surveyor"), "{}", written[0]);
    }

    #[test]
    fn a_park_the_owner_takes_is_not_alerted() {
        let (store, clock) = store();
        let (id, _) = parked(&store);
        store
            .move_park(id, OWNER, "flywheel", Some("only you can"), || Ok(()))
            .unwrap();
        clock.advance(HOUR * 5);
        assert!(alerts(&store).is_empty());
    }

    #[test]
    fn an_unparked_ticket_is_not_alerted() {
        let (store, clock) = store();
        let (id, _) = parked(&store);
        store
            .append_event(id, "unparked", &json!({"by": "flywheel"}))
            .unwrap();
        clock.advance(HOUR * 5);
        assert!(alerts(&store).is_empty());
    }

    #[test]
    fn an_event_the_taker_wrote_on_the_ticket_restarts_the_clock() {
        let (store, clock) = store();
        let (id, _) = parked(&store);
        store.waiter_opened("flywheel", None).unwrap();
        clock.advance(HOUR * 3);
        store
            .append_event(id, "note", &json!({"by": "flywheel"}))
            .unwrap();
        clock.advance(HOUR);
        assert!(alerts(&store).is_empty(), "the taker acted at 3 hours");
        clock.advance(HOUR * 3);
        assert_eq!(alerts(&store).len(), 1, "4 hours after its action");
    }

    #[test]
    fn an_event_by_another_author_does_not_restart_the_clock() {
        let (store, clock) = store();
        let (id, _) = parked(&store);
        store.waiter_opened("flywheel", None).unwrap();
        clock.advance(HOUR * 3);
        store
            .append_event(id, "note", &json!({"by": "surveyor"}))
            .unwrap();
        clock.advance(HOUR);
        assert_eq!(alerts(&store).len(), 1, "4 hours from the opening");
    }

    #[test]
    fn an_event_before_the_topic_opened_does_not_restart_the_clock() {
        let (store, clock) = store();
        let id = ticket(&store, "Fix the socket path", &[]).id;
        store
            .append_event(id, "note", &json!({"by": "flywheel"}))
            .unwrap();
        clock.advance(HOUR * 3);
        let payload = json!({"step": "check", "reason": "ci_failed", "seen": "red", "logs": []});
        store.append_event(id, "parked", &payload).unwrap();
        store.waiter_opened("flywheel", None).unwrap();
        clock.advance(HOUR * 4);
        assert_eq!(
            alerts(&store).len(),
            1,
            "4 hours from the topic, not the note"
        );
    }

    /// Another connection posts as the taker at the k-th step of the scan,
    /// for every k the scan reaches. Whenever that post lands, the owner is
    /// not alerted: the decision and the alert are one write-locked
    /// transaction, so a post either lands before it and is seen, or waits.
    #[test]
    fn a_taker_post_that_lands_during_the_scan_is_never_alerted_over() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
        use std::time::Instant;

        use crate::values::clock::fake::FakeClock;
        use crate::values::ids::Timestamp;

        const STEP: i32 = 1;

        // Each worker has its own database and two long-lived connections.
        struct Race {
            _dir: crate::store::testing::TempDir,
            store: Store,
            calls: Arc<AtomicUsize>,
            landed: Arc<AtomicI64>,
            fire_at: Arc<AtomicUsize>,
            counting: Arc<AtomicBool>,
        }
        impl Race {
            fn new() -> Self {
                let dir = crate::store::testing::TempDir::new("stale_parks", "race");
                let path = dir.join("race.db");
                let clock = Arc::new(FakeClock::new(Timestamp(1_000)));
                let store = Store::open(&path, clock.clone())
                    .unwrap()
                    .with_routing(crate::store::testing::routing());
                let (id, topic) = parked(&store);
                store.waiter_opened("flywheel", None).unwrap();
                drop(store);
                let mut store = Store::open(&path, clock.clone())
                    .unwrap()
                    .with_routing(crate::store::testing::routing());
                store
                    .conn
                    .execute_batch("DROP TRIGGER events_no_delete")
                    .unwrap();
                // A separate, read-only reference for checking every logical table
                // and resetting the AUTOINCREMENT counters, not a per-run backup.
                let baseline = dir.join("baseline.db");
                let mut reference = rusqlite::Connection::open(&baseline).unwrap();
                rusqlite::backup::Backup::new(&store.conn, &mut reference)
                    .unwrap()
                    .run_to_completion(100, Duration::ZERO, None)
                    .unwrap();
                drop(reference);
                store
                    .conn
                    .execute(
                        "ATTACH DATABASE ?1 AS baseline",
                        [baseline.to_str().unwrap()],
                    )
                    .unwrap();
                clock.advance(HOUR * 4);
                let at = 1_000 + 4 * 3_600_000;
                let other = rusqlite::Connection::open(&path).unwrap();
                other.busy_timeout(Duration::ZERO).unwrap();
                let calls = Arc::new(AtomicUsize::new(0));
                let landed = Arc::new(AtomicI64::new(0));
                let fire_at = Arc::new(AtomicUsize::new(usize::MAX));
                let counting = Arc::new(AtomicBool::new(false));
                let (counter, flag, target, active) = (
                    calls.clone(),
                    landed.clone(),
                    fire_at.clone(),
                    counting.clone(),
                );
                let _ = store.conn.progress_handler(STEP, Some(move || {
                    if active.load(Ordering::Relaxed) && counter.fetch_add(1, Ordering::Relaxed) + 1 == target.load(Ordering::Relaxed) {
                        let wrote = other.execute(
                            "INSERT INTO posts (at, sender, addressee, kind, reply_to, body, topic, ticket)
                             VALUES (?1, 'flywheel', 'owner', 'post', ?2, 'on it', ?2, ?3)",
                            rusqlite::params![at, topic, id.0],
                        );
                        if wrote.is_ok() {
                            flag.store(other.last_insert_rowid(), Ordering::Relaxed);
                        }
                    }
                    false
                }));
                Self {
                    _dir: dir,
                    store,
                    calls,
                    landed,
                    fire_at,
                    counting,
                }
            }

            fn reset(&self) {
                self.fire_at.store(usize::MAX, Ordering::Relaxed);
                self.store.conn.execute_batch(
                    "BEGIN;
                     PRAGMA defer_foreign_keys = ON;
                     DELETE FROM events WHERE seq > COALESCE((SELECT MAX(seq) FROM baseline.events), 0);
                     DELETE FROM posts WHERE id > COALESCE((SELECT MAX(id) FROM baseline.posts), 0);
                     DELETE FROM park_reminders; INSERT INTO park_reminders SELECT * FROM baseline.park_reminders;
                     DELETE FROM ticket_state; INSERT INTO ticket_state SELECT * FROM baseline.ticket_state;
                     DELETE FROM subscriptions; INSERT INTO subscriptions SELECT * FROM baseline.subscriptions;
                     DELETE FROM topic_roots; INSERT INTO topic_roots SELECT * FROM baseline.topic_roots;
                     DELETE FROM topic_last; INSERT INTO topic_last SELECT * FROM baseline.topic_last;
                     DELETE FROM live_roots; INSERT INTO live_roots SELECT * FROM baseline.live_roots;
                     DELETE FROM post_recipients; INSERT INTO post_recipients SELECT * FROM baseline.post_recipients;
                     DELETE FROM role_alerts; INSERT INTO role_alerts SELECT * FROM baseline.role_alerts;
                     DELETE FROM post_names; INSERT INTO post_names SELECT * FROM baseline.post_names;
                     DELETE FROM topic_page_keys; INSERT INTO topic_page_keys SELECT * FROM baseline.topic_page_keys;
                     DELETE FROM recent_keys; INSERT INTO recent_keys SELECT * FROM baseline.recent_keys;
                     DELETE FROM role_thread_totals; INSERT INTO role_thread_totals SELECT * FROM baseline.role_thread_totals;
                     DELETE FROM console_general_last; INSERT INTO console_general_last SELECT * FROM baseline.console_general_last;
                     DELETE FROM writes WHERE seq > COALESCE((SELECT MAX(seq) FROM baseline.writes), 0);
                     DELETE FROM sqlite_sequence;
                     INSERT INTO sqlite_sequence SELECT * FROM baseline.sqlite_sequence;
                     COMMIT;"
                ).unwrap();
            }

            fn differences(&self) -> Vec<String> {
                self.fire_at.store(usize::MAX, Ordering::Relaxed);
                let mut statement = self.store.conn.prepare(
                    "SELECT name FROM pragma_table_list WHERE schema = 'main' AND type IN ('table', 'virtual') AND name NOT LIKE 'sqlite_stat%'"
                ).unwrap();
                let names = statement
                    .query_map([], |row| row.get::<_, String>(0))
                    .unwrap();
                names.map(Result::unwrap).filter(|name| {
                    let name = name.replace('"', "\"\"");
                    let sql = format!("SELECT EXISTS(SELECT * FROM (SELECT * FROM main.\"{name}\" EXCEPT SELECT * FROM baseline.\"{name}\")) OR EXISTS(SELECT * FROM (SELECT * FROM baseline.\"{name}\" EXCEPT SELECT * FROM main.\"{name}\"))");
                    self.store.conn.query_row(&sql, [], |row| row.get::<_, bool>(0)).unwrap()
                }).collect()
            }

            fn scan(&self, step: usize) -> (usize, Option<i64>, Vec<i64>) {
                self.calls.store(0, Ordering::Relaxed);
                self.landed.store(0, Ordering::Relaxed);
                self.fire_at.store(step, Ordering::Relaxed);
                self.counting.store(true, Ordering::Relaxed);
                let written = self.store.alert_stale_parks(4, 30).unwrap();
                self.counting.store(false, Ordering::Relaxed);
                let post = Some(self.landed.load(Ordering::Relaxed)).filter(|id| *id > 0);
                (
                    self.calls.load(Ordering::Relaxed),
                    post,
                    written.iter().map(|alert| alert.id).collect(),
                )
            }
        }

        let race = Race::new();
        let (total, _, written) = race.scan(usize::MAX);
        eprintln!(
            "scan VM steps: {total}; changed tables: {:?}",
            race.differences()
        );
        assert_eq!(written.len(), 1, "nothing posted: alerted");
        assert!(total > 1);
        race.reset();
        assert_eq!(race.differences(), Vec::<String>::new(), "count run reset");
        let (mut reset_time, mut scan_time) = (Duration::ZERO, Duration::ZERO);
        for k in 1..=50 {
            let start = Instant::now();
            race.scan(k);
            scan_time += start.elapsed();
            let start = Instant::now();
            race.reset();
            reset_time += start.elapsed();
        }
        eprintln!("50 runs: scan {scan_time:?}, put-back {reset_time:?}");
        let landed_once = std::thread::scope(|scope| {
            let mut workers = Vec::new();
            for worker in 0..4 {
                workers.push(scope.spawn(move || {
                    let race = Race::new();
                    let mut landed_once = false;
                    for k in (worker + 1..=total).step_by(4) {
                        let (_, post, written) = race.scan(k);
                        landed_once |= post.is_some();
                        if let Some(post) = post {
                            assert!(
                                written.iter().all(|alert| *alert < post),
                                "post at step {k}"
                            );
                        }
                        race.reset();
                    }
                    assert_eq!(race.differences(), Vec::<String>::new(), "last run reset");
                    landed_once
                }));
            }
            workers
                .into_iter()
                .map(|worker| worker.join().unwrap())
                .fold(false, |a, b| a | b)
        });
        assert!(landed_once, "some step let the post land");
    }

    /// A pass reads the parks once and writes only for a park it alerts or
    /// an alert it resolves: with nothing to do it takes no write lock, so
    /// another writer holding the lock neither waits for it nor fails it
    /// (t-942).
    #[test]
    fn a_pass_with_nothing_stale_takes_no_write_lock() {
        use std::sync::Arc;

        use crate::values::clock::fake::FakeClock;
        use crate::values::ids::Timestamp;

        let dir = crate::store::testing::TempDir::new("stale_parks", "no_lock");
        let path = dir.join("yard.db");
        let clock = Arc::new(FakeClock::new(Timestamp(1_000)));
        let store = Store::open(&path, clock.clone())
            .unwrap()
            .with_routing(crate::store::testing::routing());
        let (_, topic) = parked(&store);
        clock.advance(MINUTE * 30);
        assert_eq!(alerts(&store).len(), 1, "the alert fired");
        for _ in 0..3 {
            parked(&store);
        }
        store.conn.busy_timeout(Duration::ZERO).unwrap();
        let other = rusqlite::Connection::open(&path).unwrap();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        clock.advance(MINUTE * 10);
        assert!(
            store.alert_stale_parks(4, 30).unwrap().is_empty(),
            "nothing new is stale and the old alert stands"
        );
        other.execute_batch("COMMIT").unwrap();
        assert!(open_alert(&store, topic).is_some(), "the alert stands");
    }

    /// The clearing line `yardd` wrote on the alert for `topic`: the body of
    /// the resolving `event` in the alert's own thread. The thread stays
    /// open and the owner owes nothing on it.
    fn clearing_line(store: &Store, topic: i64) -> String {
        let root = store
            .conn
            .query_row(
                "SELECT id FROM posts WHERE topic IS NULL AND sender = 'yardd' AND kind = 'alert'
                   AND detail LIKE ?1",
                [format!("%card: {}", super::stale_park_key(topic))],
                |row| row.get(0),
            )
            .unwrap();
        let thread = store.topic(root).unwrap();
        let line = thread
            .replies
            .iter()
            .find(|post| post.kind == PostKind::Event && post.detail.is_some())
            .expect("a clearing line on the alert's thread");
        assert_eq!(line.sender, "yardd");
        assert!(!line.body.trim().is_empty(), "a nonempty clearing line");
        assert!(
            thread
                .replies
                .iter()
                .all(|post| post.kind != PostKind::Post || post.sender != "yardd"),
            "resolving writes only its event"
        );
        assert!(!thread.open, "the resolved thread is settled");
        assert!(
            thread.needs(OWNER).is_none(),
            "nothing on it needs the owner"
        );
        line.body.clone()
    }

    #[test]
    fn an_unparked_ticket_resolves_its_stale_alert() {
        let (store, clock) = store();
        let (id, topic) = parked(&store);
        store.waiter_opened("flywheel", None).unwrap();
        clock.advance(HOUR * 4);
        assert_eq!(alerts(&store).len(), 1, "the alert fired");
        let key = super::stale_park_key(topic);
        assert!(
            store.open_card(&key).unwrap().is_some(),
            "the alert is open"
        );
        store.unpark(id, "flywheel", || Ok(())).unwrap();
        alerts(&store);
        assert!(
            store.open_card(&key).unwrap().is_none(),
            "the park ended: the stale alert must be resolved"
        );
        assert_eq!(clearing_line(&store, topic), "The park ended.");
    }

    /// The open stale alert for `topic`, after a pass.
    fn open_alert(store: &Store, topic: i64) -> Option<i64> {
        alerts(store);
        store.open_card(&super::stale_park_key(topic)).unwrap()
    }

    #[test]
    fn a_moved_park_resolves_the_old_takers_alert() {
        let (store, clock) = store();
        let (id, topic) = parked(&store);
        clock.advance(MINUTE * 30);
        assert_eq!(alerts(&store).len(), 1, "the alert fired");
        assert!(open_alert(&store, topic).is_some(), "still parked: open");
        store
            .move_park(id, "surveyor", "flywheel", Some("a judgement"), || Ok(()))
            .unwrap();
        assert!(open_alert(&store, topic).is_none(), "the move resolves it");
        assert_eq!(clearing_line(&store, topic), "The park ended.");
    }

    #[test]
    fn a_closed_ticket_resolves_its_stale_alert() {
        let (store, clock) = store();
        let (id, topic) = parked(&store);
        clock.advance(MINUTE * 30);
        assert_eq!(alerts(&store).len(), 1, "the alert fired");
        store.close_ticket(id).unwrap();
        assert!(open_alert(&store, topic).is_none(), "the close resolves it");
        // The close ends the park's topic too, so the park-ended line wins.
        assert_eq!(clearing_line(&store, topic), "The park ended.");
    }

    #[test]
    fn a_taker_action_after_the_alert_resolves_it() {
        let (store, clock) = store();
        let (id, topic) = parked(&store);
        clock.advance(MINUTE * 30);
        assert_eq!(alerts(&store).len(), 1, "the alert fired");
        clock.advance(MINUTE);
        assert!(open_alert(&store, topic).is_some(), "no action: open");
        store
            .append_event(id, "note", &json!({"by": "surveyor"}))
            .unwrap();
        assert!(open_alert(&store, topic).is_some(), "not the taker: open");
        store
            .append_event(id, "note", &json!({"by": "flywheel"}))
            .unwrap();
        assert!(open_alert(&store, topic).is_none(), "the taker acted");
        assert_eq!(clearing_line(&store, topic), "Flywheel acted on the park.");
    }

    /// Resolving closes nothing: the taker acts, the ticket stays parked,
    /// and the owner and the taker can still reply in the alert's thread.
    #[test]
    fn a_resolved_alerts_thread_still_takes_replies() {
        let (store, clock) = store();
        let (id, topic) = parked(&store);
        clock.advance(MINUTE * 30);
        assert_eq!(alerts(&store).len(), 1, "the alert fired");
        let alert = open_alert(&store, topic).expect("the alert is open");
        store
            .append_event(id, "note", &json!({"by": "flywheel"}))
            .unwrap();
        assert!(open_alert(&store, topic).is_none(), "the taker acted");
        assert_eq!(clearing_line(&store, topic), "Flywheel acted on the park.");
        assert_eq!(
            store.parks().unwrap().len(),
            1,
            "the ticket is still parked"
        );
        for sender in [OWNER, "flywheel"] {
            store
                .new_post(&NewPost {
                    sender: sender.into(),
                    addressee: None,
                    kind: PostKind::Post,
                    ticket: Some(id),
                    reply_to: Some(alert),
                    body: "still here".into(),
                })
                .unwrap_or_else(|error| panic!("{sender} replies: {error}"));
        }
    }

    /// The clock does not move between the alert and the taker's action, so
    /// both carry one timestamp: the action still comes after the alert.
    #[test]
    fn a_taker_event_in_the_alerts_own_millisecond_resolves_it() {
        let (store, clock) = store();
        let (id, topic) = parked(&store);
        clock.advance(MINUTE * 30);
        assert_eq!(alerts(&store).len(), 1, "the alert fired");
        store
            .append_event(id, "note", &json!({"by": "flywheel"}))
            .unwrap();
        assert!(open_alert(&store, topic).is_none(), "the taker acted");
        assert_eq!(clearing_line(&store, topic), "Flywheel acted on the park.");
    }

    #[test]
    fn a_taker_post_in_an_old_park_threads_alert_millisecond_resolves_it() {
        let (store, clock) = store();
        let (id, _) = parked(&store);
        let topic = store
            .old_park_thread(id, "flywheel", &[], "parked")
            .unwrap();
        clock.advance(MINUTE * 30);
        assert_eq!(alerts(&store).len(), 1, "the alert fired");
        store
            .new_post(&NewPost {
                sender: "flywheel".into(),
                addressee: None,
                kind: PostKind::Post,
                ticket: Some(id),
                reply_to: Some(topic),
                body: "looking at the log".into(),
            })
            .unwrap();
        assert!(open_alert(&store, topic).is_none(), "the taker posted");
        assert_eq!(clearing_line(&store, topic), "Flywheel acted on the park.");
    }

    #[test]
    fn a_settled_park_resolves_its_stale_alert() {
        let (store, clock) = store();
        let (id, topic) = parked(&store);
        clock.advance(MINUTE * 30);
        assert_eq!(alerts(&store).len(), 1, "the alert fired");
        store
            .append_event(id, "unparked", &json!({"by": "flywheel", "settled": true}))
            .unwrap();
        assert!(
            open_alert(&store, topic).is_none(),
            "the settle resolves it"
        );
        assert_eq!(clearing_line(&store, topic), "The park ended.");
    }

    /// Alerts written before resolving existed, for parks that ended with no
    /// pass between: the first pass resolves each, one per topic.
    #[test]
    fn the_first_pass_resolves_alerts_whose_parks_already_ended() {
        let (store, clock) = store();
        let (id, first) = parked(&store);
        clock.advance(MINUTE * 30);
        assert_eq!(alerts(&store).len(), 1);
        store
            .move_park(id, "surveyor", "flywheel", Some("a judgement"), || Ok(()))
            .unwrap();
        let second = store.open_park(id).unwrap().unwrap().id;
        clock.advance(MINUTE * 30);
        // Written as the old pass did: the alert alone, no resolving.
        let park = store.parks().unwrap().into_iter().next().unwrap();
        store
            .stale_park_alert(&park, false, 0, None, None)
            .unwrap()
            .unwrap();
        store
            .append_event(id, "unparked", &json!({"by": "owner"}))
            .unwrap();
        for topic in [first, second] {
            let key = super::stale_park_key(topic);
            assert!(store.open_card(&key).unwrap().is_some(), "{topic} open");
        }
        assert!(alerts(&store).is_empty(), "the first pass alerts nothing");
        for topic in [first, second] {
            let key = super::stale_park_key(topic);
            assert!(store.open_card(&key).unwrap().is_none(), "{topic} resolved");
            assert!(!clearing_line(&store, topic).is_empty());
        }
    }

    /// t-1229: a role waiting on the owner's answer is not blamed.
    #[test]
    fn a_park_whose_role_asked_the_owner_a_question_is_not_alerted() {
        let (store, clock) = store();
        let (id, _) = parked(&store);
        store
            .new_post(&NewPost {
                sender: "flywheel".into(),
                addressee: Some(OWNER.into()),
                kind: PostKind::Question,
                ticket: Some(id),
                reply_to: None,
                body: "Should the table exist at all?".into(),
            })
            .unwrap();
        clock.advance(HOUR * 5);
        assert!(alerts(&store).is_empty(), "the owner holds the next move");
    }

    /// flywheel's question to the owner on the park's ticket.
    fn ask_owner(store: &Store, id: TicketId) -> i64 {
        store
            .new_post(&NewPost {
                sender: "flywheel".into(),
                addressee: Some(OWNER.into()),
                kind: PostKind::Question,
                ticket: Some(id),
                reply_to: None,
                body: "Should the table exist at all?".into(),
            })
            .unwrap()
            .id
    }

    /// D-1229-1: the owner's answer restarts the clock, which then runs its
    /// full limit before the alert names the role and its next step.
    #[test]
    fn an_answered_owner_question_restarts_the_clock() {
        let (store, clock) = store();
        let (id, _) = parked(&store);
        store.waiter_opened("flywheel", None).unwrap();
        let question = ask_owner(&store, id);
        clock.advance(HOUR * 5);
        assert!(alerts(&store).is_empty(), "open: the owner holds the move");
        store
            .new_post(&NewPost {
                sender: OWNER.into(),
                addressee: None,
                kind: PostKind::Answer,
                ticket: None,
                reply_to: Some(question),
                body: "Build it with a fallback.".into(),
            })
            .unwrap();
        assert!(alerts(&store).is_empty(), "answered: no alert at once");
        clock.advance(HOUR * 3 + MINUTE * 59);
        assert!(
            alerts(&store).is_empty(),
            "not before 4 hours from the answer"
        );
        clock.advance(MINUTE);
        let written = store.alert_stale_parks(4, 30).unwrap();
        assert_eq!(written.len(), 1);
        let alert = &written[0];
        assert!(
            alert.body.contains("flywheel has not acted"),
            "{}",
            alert.body
        );
        assert!(alert.body.contains("4 hours"), "{}", alert.body);
        let detail = alert.detail.clone().unwrap_or_default();
        assert!(detail.contains("yard unpark t-1"), "{detail}");
    }

    /// D-1229-1: a withdrawn question restarts the clock as an answer does.
    #[test]
    fn a_withdrawn_owner_question_restarts_the_clock() {
        let (store, clock) = store();
        let (id, _) = parked(&store);
        let question = ask_owner(&store, id);
        clock.advance(HOUR);
        assert!(alerts(&store).is_empty(), "open: the owner holds the move");
        store
            .resolve_topic(question, "yardd", Some("Withdrawn"))
            .unwrap();
        assert!(alerts(&store).is_empty(), "withdrawn: no alert at once");
        clock.advance(MINUTE * 29);
        assert!(alerts(&store).is_empty(), "not before 30 minutes from it");
        clock.advance(MINUTE);
        let written = alerts(&store);
        assert_eq!(written.len(), 1);
        assert!(
            written[0].contains("flywheel has not acted"),
            "{}",
            written[0]
        );
    }

    /// A plain post to the owner on the ticket holds the clock until the
    /// owner writes after it.
    #[test]
    fn a_post_to_the_owner_holds_the_clock_until_the_owner_replies() {
        let (store, clock) = store();
        let (id, _) = parked(&store);
        let post = store
            .new_post(&NewPost {
                sender: "flywheel".into(),
                addressee: Some(OWNER.into()),
                kind: PostKind::Post,
                ticket: Some(id),
                reply_to: None,
                body: "The table needs your call.".into(),
            })
            .unwrap();
        clock.advance(HOUR);
        assert!(alerts(&store).is_empty(), "the owner holds the move");
        store
            .new_post(&NewPost {
                sender: OWNER.into(),
                addressee: None,
                kind: PostKind::Post,
                ticket: None,
                reply_to: Some(post.id),
                body: "Drop it.".into(),
            })
            .unwrap();
        clock.advance(MINUTE * 29);
        assert!(
            alerts(&store).is_empty(),
            "the clock restarted at the reply"
        );
        clock.advance(MINUTE);
        assert_eq!(alerts(&store).len(), 1);
    }

    /// A question to the owner asked after the alert resolves it.
    #[test]
    fn an_owner_question_after_the_alert_resolves_it() {
        let (store, clock) = store();
        let (id, topic) = parked(&store);
        clock.advance(MINUTE * 30);
        assert_eq!(alerts(&store).len(), 1);
        assert!(open_alert(&store, topic).is_some());
        clock.advance(MINUTE);
        let question = ask_owner(&store, id);
        assert!(alerts(&store).is_empty());
        assert!(
            open_alert(&store, topic).is_none(),
            "the question resolves it"
        );
        store
            .new_post(&NewPost {
                sender: OWNER.into(),
                addressee: None,
                kind: PostKind::Answer,
                ticket: None,
                reply_to: Some(question),
                body: "Build it.".into(),
            })
            .unwrap();
        clock.advance(MINUTE * 29);
        assert!(alerts(&store).is_empty(), "the clock restarted");
        clock.advance(MINUTE);
        let again = alerts(&store);
        assert_eq!(again.len(), 1, "a new alert after the restarted clock");
        assert!(again[0].contains("flywheel has not acted"), "{}", again[0]);
    }

    /// F-5470: a post to the owner the role writes in the topic the ticket
    /// was filed from, with no ticket of its own, holds the clock too.
    #[test]
    fn a_post_in_the_filing_topic_without_a_ticket_is_not_alerted() {
        let (store, clock) = store();
        let (id, _) = parked(&store);
        let root = store
            .new_post(&NewPost {
                sender: "flywheel".into(),
                addressee: Some(OWNER.into()),
                kind: PostKind::Post,
                ticket: None,
                reply_to: None,
                body: "Should the table exist at all?".into(),
            })
            .unwrap()
            .id;
        store
            .conn
            .execute(
                "INSERT INTO activations (role, subject_kind, subject_id, state, queued_at)
                 VALUES ('flywheel', 'topic', ?1, 'queued', 0)",
                [root.to_string()],
            )
            .unwrap();
        let activation = store.conn.last_insert_rowid();
        store
            .conn
            .execute(
                "UPDATE tickets SET activation = ?2 WHERE id = ?1",
                rusqlite::params![id.0, activation],
            )
            .unwrap();
        clock.advance(HOUR * 5);
        assert!(alerts(&store).is_empty(), "the owner holds the next move");
    }

    /// Its taker stopped the job itself, so no waiter is not absence: the
    /// limit is `stale_hours` from the park. Another's stop keeps the
    /// absent taker's limit.
    #[test]
    fn a_takers_own_stop_is_alerted_after_stale_hours_from_the_park() {
        for (own, limit) in [(true, HOUR * 4), (false, MINUTE * 30)] {
            let (store, clock) = store();
            let mut routing = crate::store::testing::team();
            routing
                .parks
                .insert("stopped".to_string(), "flywheel".to_string());
            let store = store.with_routing(routing);
            let id = ticket(&store, "Fix the socket path", &[]).id;
            let by = if own { "flywheel" } else { "surveyor" };
            let payload = json!({"step": "build", "reason": "stopped", "seen": "x",
                "logs": [], "stopped_by": by});
            store.append_event(id, "parked", &payload).unwrap();
            clock.advance(limit - MINUTE);
            assert!(alerts(&store).is_empty(), "stopped by {by}");
            clock.advance(MINUTE);
            assert_eq!(alerts(&store).len(), 1, "stopped by {by}");
        }
    }

    /// Moved back to the role that stopped it, then parked again by the
    /// conductor for the same stopped job: the absent taker's limit holds.
    #[test]
    fn a_stop_repeated_after_a_move_keeps_the_absent_takers_limit() {
        let (store, clock) = store();
        let id = ticket(&store, "Fix the socket path", &[]).id;
        let payload = json!({"step": "build", "reason": "stopped", "seen": "x", "logs": []});
        store
            .append_event(id, "job.stopped", &json!({"job": 1, "by": "surveyor"}))
            .unwrap();
        store.append_event(id, "parked", &payload).unwrap();
        for to in ["flywheel", "surveyor"] {
            store
                .move_park(id, to, "flywheel", Some("yours"), || Ok(()))
                .unwrap();
        }
        store.append_event(id, "parked", &payload).unwrap();
        clock.advance(MINUTE * 29);
        assert!(alerts(&store).is_empty());
        clock.advance(MINUTE);
        assert_eq!(alerts(&store).len(), 1);
    }
}
