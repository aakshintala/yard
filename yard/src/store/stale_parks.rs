//! A park nobody acts on reaches the owner (`docs/design/parks.md`,
//! section 4; ticket P3).
//!
//! The clock of a park starts when its topic opens, so a `park.moved`,
//! which opens a new topic to the new taker, starts a fresh clock and
//! allows a fresh alert (D-149-1). It restarts at each action of the taker
//! on the park: a post in the park's topic, or an event on the ticket the
//! taker wrote (`by`) since the topic opened. Measuring actions, not posts
//! alone, keeps the rule when the board stops giving a park a thread.

use rusqlite::params;

use super::cards::{Card, cap, duration_words};
use super::posts::{OWNER, PostKind};
use super::{Park, Post, Store, StoreError};

/// The key of the owner's alert for the park whose topic is `topic`: one
/// per topic, so one per taker.
pub fn stale_park_key(topic: i64) -> String {
    format!("park stale {topic}")
}

impl Store {
    /// Alert the owner of each park whose taker has not acted on it for
    /// `stale_hours`, or for `absent_minutes` while the taker has no running
    /// activation and no connected `yard wait`. A park the owner takes is
    /// skipped: it is already the owner's (D-149-1). One alert per park
    /// topic, never repeated. Returns the alerts written.
    pub fn alert_stale_parks(
        &self,
        stale_hours: u32,
        absent_minutes: u32,
    ) -> Result<Vec<Post>, StoreError> {
        let mut written = Vec::new();
        for park in self.parks()? {
            // Each park is decided and written in one transaction that takes
            // the write lock first, so a taker's post, unpark or move cannot
            // land between the reads and the alert.
            let alert =
                self.joined(|| self.alert_if_stale(park.topic, stale_hours, absent_minutes))?;
            written.extend(alert);
        }
        Ok(written)
    }

    /// The alert for the park whose topic is `topic`, if it is still open
    /// with the taker it had and is stale. Run inside one transaction.
    fn alert_if_stale(
        &self,
        topic: i64,
        stale_hours: u32,
        absent_minutes: u32,
    ) -> Result<Option<Post>, StoreError> {
        let Some(park) = self.parks()?.into_iter().find(|park| park.topic == topic) else {
            return Ok(None);
        };
        if park.taker == OWNER {
            return Ok(None);
        }
        let running = self
            .running_activations()?
            .into_iter()
            .any(|activation| activation.role == park.taker);
        let now = self.now().0;
        let there = running || self.connected(&park.taker, None)?;
        let limit_ms = match there {
            true => i64::from(stale_hours) * 3_600_000,
            false => i64::from(absent_minutes) * 60_000,
        };
        let last = self.last_taker_action(&park)?;
        if now - last < limit_ms {
            return Ok(None);
        }
        self.stale_park_alert(&park, there, now - last)
    }

    /// When the taker last acted on `park`: the latest of the topic's
    /// opening, the taker's last post in it, and the taker's last event on
    /// the ticket since the topic opened.
    fn last_taker_action(&self, park: &Park) -> Result<i64, StoreError> {
        let (opened, posted): (i64, Option<i64>) = self.conn.query_row(
            "SELECT r.at, (SELECT MAX(c.at) FROM posts c WHERE c.topic = r.id AND c.sender = ?2)
             FROM posts r WHERE r.id = ?1",
            params![park.topic, park.taker],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let acted = self
            .events(park.ticket)?
            .into_iter()
            .filter(|event| event.at.0 >= opened)
            .filter(|event| event.payload.get("by").and_then(|by| by.as_str()) == Some(&park.taker))
            .map(|event| event.at.0)
            .max();
        Ok(posted.into_iter().chain(acted).fold(opened, i64::max))
    }

    fn stale_park_alert(
        &self,
        park: &Park,
        there: bool,
        quiet_ms: i64,
    ) -> Result<Option<Post>, StoreError> {
        let ticket = self.ticket(park.ticket)?;
        let age = duration_words(self.now().0 - park.since.0);
        let quiet = duration_words(quiet_ms);
        let taker = cap(&park.taker);
        let means = match there {
            true => format!("{taker} has not acted on it for {quiet}."),
            false => format!(
                "{taker} has not acted on it for {quiet}, and is not running: no activation \
                 and no connected `yard wait`."
            ),
        };
        let card = Card {
            first: format!(
                "{} ({}) has been stopped for {age} and {} has not acted",
                ticket.title, park.ticket, park.taker
            ),
            means,
            act: Vec::new(),
            evidence: vec![
                format!("Ticket: {} ({})", ticket.title, park.ticket),
                format!("Reason: {}", park.reason),
                format!("Taker: {}", park.taker),
                format!("Parked for: {age}"),
            ],
            detail: Some(format!(
                "The park's topic is post {}. `yard park move {} --to <role> --why <text>` \
                 hands it on; `yard unpark {}` lets it continue.",
                park.topic, park.ticket, park.ticket
            )),
            key: None,
        };
        self.card_once(
            PostKind::Alert,
            OWNER,
            Some(park.ticket),
            &stale_park_key(park.topic),
            card,
        )
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use serde_json::json;

    use crate::store::testing::{store, ticket};
    use crate::store::{NewPost, OWNER, PostKind, Store};
    use crate::types::TicketId;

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
        for part in [
            "Fix the socket path",
            "t-1",
            "ci_failed",
            "flywheel",
            "4 hours",
        ] {
            assert!(alert.body.contains(part), "{part} in {}", alert.body);
        }
        clock.advance(HOUR * 4);
        assert!(alerts(&store).is_empty(), "none again at 8 hours");
    }

    #[test]
    fn a_post_from_the_taker_at_three_hours_restarts_the_clock() {
        let (store, clock) = store();
        let (id, topic) = parked(&store);
        store.waiter_opened("flywheel", None).unwrap();
        clock.advance(HOUR * 3);
        store
            .new_post(&NewPost {
                sender: "flywheel".into(),
                addressee: None,
                kind: PostKind::Reply,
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
    fn a_taker_with_no_waiter_is_reported_after_thirty_minutes() {
        let (store, clock) = store();
        parked(&store);
        clock.advance(MINUTE * 29);
        assert!(alerts(&store).is_empty());
        clock.advance(MINUTE);
        let written = alerts(&store);
        assert_eq!(written.len(), 1);
        assert!(written[0].contains("not running"), "{}", written[0]);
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
            .move_park(id, "surveyor", "flywheel", "a judgement", || Ok(()))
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
            .move_park(id, OWNER, "flywheel", "only you can", || Ok(()))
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
}
