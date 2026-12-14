//! The owner's cards of one pass (console-api.md, Alerts a role acts on):
//! alerts raised in the window after `yardd` started, judged once it has
//! passed, and alerts whose role went quiet. More than three due at once go
//! to the owner as one card.

use rusqlite::params;

use super::{ROW, row_alert};
use crate::store::cards::{Card, cap};
use crate::store::posts::{OWNER, Post, PostKind};
use crate::store::{Store, StoreError};

/// The most owner cards one pass writes one by one; more go as one card.
const BATCH_AFTER: usize = 3;

impl Store {
    /// Send the owner each alert due in this pass: one raised in the window
    /// after `yardd` started whose role is not there once the window has
    /// passed, and one whose cause is open and whose role has not written
    /// on it for `minutes`, counted from the alert or the role's last post
    /// on it, whichever is later. More than three go as one card. Returns
    /// the cards written.
    pub fn alert_owner_quiet(&self, minutes: u32) -> Result<Vec<Post>, StoreError> {
        self.joined(|| {
            let mut due = self.due_after_start()?;
            let ids: Vec<i64> = self
                .conn
                .prepare(
                    "SELECT id FROM role_alerts
                     WHERE ended_at IS NULL AND owner IS NULL AND post IS NOT NULL ORDER BY id",
                )?
                .query_map([], |row| row.get(0))?
                .collect::<Result<_, _>>()?;
            for id in ids {
                if due.iter().any(|(due, _)| *due == id) {
                    continue;
                }
                if let Some(opening) = self.quiet_opening(id, minutes)? {
                    due.push((id, opening));
                }
            }
            if due.len() <= BATCH_AFTER {
                return due
                    .iter()
                    .map(|(id, opening)| self.owner_card_of(*id, opening, None))
                    .collect();
            }
            Ok(vec![self.owner_batch(&due)?])
        })
    }

    /// The alerts raised to a role in the window after `yardd` started,
    /// with the opening of their owner's card, once that window has passed:
    /// each whose role is not there now. Judged once a start.
    fn due_after_start(&self) -> Result<Vec<(i64, String)>, StoreError> {
        let Some((started, false)) = self.service_start()? else {
            return Ok(Vec::new());
        };
        if self.now().0 < started + self.present_ms() {
            return Ok(Vec::new());
        }
        let alerts: Vec<(i64, String)> = self
            .conn
            .prepare(
                "SELECT id, role FROM role_alerts
                 WHERE ended_at IS NULL AND owner IS NULL AND post IS NOT NULL AND at >= ?1
                 ORDER BY id",
            )?
            .query_map([started], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?;
        let mut due = Vec::new();
        for (id, role) in alerts {
            if !self.reachable(&role, None)? {
                due.push((
                    id,
                    format!("{} would have had this and is not running.", cap(&role)),
                ));
            }
        }
        self.conn
            .execute("UPDATE service_start SET judged = 1 WHERE id = 1", [])?;
        Ok(due)
    }

    /// One owner's card for every alert of `due`: "<n> things wait on you",
    /// a line per alert with its first line, its opening and a link to the
    /// role's thread, where its controls are. Each alert counts as sent.
    fn owner_batch(&self, due: &[(i64, String)]) -> Result<Post, StoreError> {
        let mut lines = Vec::new();
        for (id, opening) in due {
            let alert = self.conn.query_row(
                &format!("SELECT {ROW} FROM role_alerts WHERE id = ?1"),
                [id],
                row_alert,
            )?;
            let card: String =
                self.conn
                    .query_row("SELECT card FROM role_alerts WHERE id = ?1", [id], |row| {
                        row.get(0)
                    })?;
            let card: Card = serde_json::from_str(&card)?;
            let link = alert.post.map_or(String::new(), |post| format!(" #{post}"));
            lines.push(format!("{}: {opening}{link}", card.first));
        }
        let ids: Vec<String> = due.iter().map(|(id, _)| id.to_string()).collect();
        let card = Card {
            first: format!("{} things wait on you", due.len()),
            means: "Each is an alert its role did not take; its thread has its controls."
                .to_string(),
            act: vec!["Open a line's thread to act on it.".to_string()],
            evidence: lines,
            detail: Some(format!("alerts {}", ids.join(", "))),
            key: None,
        }
        .keyed(&format!("owner alerts {}", ids.join(",")));
        let post = self.write_card(PostKind::Alert, OWNER, None, None, &card)?;
        for (id, _) in due {
            self.conn.execute(
                "UPDATE role_alerts SET owner = ?2 WHERE id = ?1",
                params![id, post.id],
            )?;
        }
        Ok(post)
    }

    /// The owner's card `card` of an alert that just ended, when no other
    /// alert it stands for is open: a card for several alerts closes with
    /// the last of them.
    pub(super) fn owner_card_done(&self, card: Option<i64>) -> Result<Option<i64>, StoreError> {
        let Some(card) = card else {
            return Ok(None);
        };
        let open: bool = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM role_alerts WHERE owner = ?1 AND ended_at IS NULL)",
            [card],
            |row| row.get(0),
        )?;
        Ok((!open).then_some(card))
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use crate::store::alerts::{AlertKind, Raise};
    use crate::store::cards::Card;
    use crate::store::posts::Post;
    use crate::store::testing::store;
    use crate::store::{Store, StoreError};

    const MINUTE: Duration = Duration::from_secs(60);

    fn raise(store: &Store, key: &str) -> Result<Option<Post>, StoreError> {
        store.raise_alert(Raise {
            kind: AlertKind::GithubRepo,
            key: key.to_string(),
            card: Card {
                first: format!("GitHub has not answered for {key}"),
                means: "One ticket waits.".to_string(),
                act: vec!["Nothing is needed from you: switchyard has it.".to_string()],
                evidence: Vec::new(),
                detail: None,
                key: None,
            },
            ticket: None,
            subject: None,
            away: None,
        })
    }

    fn owner_alerts(store: &Store) -> Vec<Post> {
        let ids: Vec<i64> = store
            .conn
            .prepare(
                "SELECT id FROM posts WHERE addressee = 'owner' AND kind = 'alert' ORDER BY id",
            )
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        ids.into_iter().map(|id| store.post(id).unwrap()).collect()
    }

    #[test]
    fn no_not_there_card_inside_the_start_window_and_one_still_due_is_judged_after() {
        let (store, clock) = store();
        store.service_started().unwrap();
        // switchyard has no wait and no activation can start for it.
        let to_role = raise(&store, "github:a").unwrap().unwrap();
        assert_eq!(to_role.addressee, "switchyard", "present after the start");
        assert!(owner_alerts(&store).is_empty());
        clock.advance(10 * MINUTE);
        assert!(store.alert_owner_quiet(60).unwrap().is_empty(), "inside");
        assert!(owner_alerts(&store).is_empty());
        clock.advance(10 * MINUTE);
        let [card] = store.alert_owner_quiet(60).unwrap().try_into().unwrap();
        assert!(
            card.body
                .contains("Switchyard would have had this and is not running."),
            "{}",
            card.body
        );
        // Judged once: a later alert goes by the rule as it stands.
        assert!(store.alert_owner_quiet(60).unwrap().is_empty());
    }

    #[test]
    fn a_role_present_when_the_start_window_ends_keeps_its_alert() {
        let (store, clock) = store();
        store.service_started().unwrap();
        raise(&store, "github:a").unwrap().unwrap();
        clock.advance(15 * MINUTE);
        store.waiter_opened("switchyard", None).unwrap();
        clock.advance(5 * MINUTE);
        assert!(store.alert_owner_quiet(60).unwrap().is_empty());
        assert!(owner_alerts(&store).is_empty());
    }

    #[test]
    fn more_than_three_cards_due_in_one_pass_go_as_one() {
        let (store, clock) = store();
        store.waiter_opened("switchyard", None).unwrap();
        let roots: Vec<i64> = ["github:a", "github:b", "github:c", "github:d"]
            .iter()
            .map(|key| raise(&store, key).unwrap().unwrap().id)
            .collect();
        clock.advance(61 * MINUTE);
        let [card] = store.alert_owner_quiet(60).unwrap().try_into().unwrap();
        assert!(
            card.body.starts_with("4 things wait on you"),
            "{}",
            card.body
        );
        for (root, key) in roots.iter().zip(["a", "b", "c", "d"]) {
            assert!(
                card.body.contains(&format!(
                    "GitHub has not answered for github:{key}: Switchyard has had this for"
                )) && card.body.contains(&format!("#{root}")),
                "{}",
                card.body
            );
        }
        // Each counts as sent.
        clock.advance(61 * MINUTE);
        assert!(store.alert_owner_quiet(60).unwrap().is_empty());
        assert_eq!(owner_alerts(&store).len(), 1);
        // The card closes with the last of its alerts.
        store
            .end_alerts("github:a", "GitHub answers again")
            .unwrap();
        assert!(store.topic(card.id).unwrap().open);
        for key in ["github:b", "github:c", "github:d"] {
            store.end_alerts(key, "GitHub answers again").unwrap();
        }
        assert!(!store.topic(card.id).unwrap().open);
    }

    #[test]
    fn three_cards_due_in_one_pass_go_one_by_one() {
        let (store, clock) = store();
        store.waiter_opened("switchyard", None).unwrap();
        for key in ["github:a", "github:b", "github:c"] {
            raise(&store, key).unwrap().unwrap();
        }
        clock.advance(61 * MINUTE);
        assert_eq!(store.alert_owner_quiet(60).unwrap().len(), 3);
    }
}
