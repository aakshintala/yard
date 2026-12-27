//! One alert for a role that keeps failing (console-api.md, Alerts a role
//! acts on). While a failed-twice alert about a role is open it gathers the
//! role's further failures and its stale parks: one piece of work per
//! ticket or thread. It ends when an activation of the role ends well, and
//! reminds its holder once after 60 minutes.

use rusqlite::{OptionalExtension, params};

use super::{AlertKind, ROW, RoleAlert, row_alert};
use crate::store::activations::failed_prefix;
use crate::store::cards::{BODY_MAX_BYTES, Card};
use crate::store::posts::Post;
use crate::store::{Labels, Store, StoreError, Subject, SubjectKind};
use crate::types::TicketId;

/// What the reminder on the owner's card starts with: `yardd`'s one `event`
/// that sends a push (`push::notice_for`).
pub(crate) const STILL_FAILING: &str = "Still failing after 60 minutes: ";

const REMIND_AFTER_MS: i64 = 60 * 60_000;

fn pieces(count: i64) -> String {
    match count {
        1 => "1 piece of work".to_string(),
        n => format!("{n} pieces of work"),
    }
}

/// `text` in parts of at most `max` bytes (4 or more), cut between lines
/// where one fits.
fn parts(text: &str, max: usize) -> Vec<String> {
    let mut parts = Vec::new();
    let mut rest = text;
    while rest.len() > max {
        let fits = rest.floor_char_boundary(max + 1);
        let (cut, skip) = match rest[..fits].rfind('\n') {
            Some(at) if at > 0 => (at, 1),
            _ => (rest.floor_char_boundary(max), 0),
        };
        parts.push(rest[..cut].to_string());
        rest = &rest[cut + skip..];
    }
    parts.push(rest.to_string());
    parts
}

impl Store {
    /// What one piece of work is, for counting: the ticket, else the
    /// thread, else the subject.
    pub(in crate::store) fn alert_work_of(
        &self,
        subject: Subject,
        ticket: Option<TicketId>,
    ) -> Result<String, StoreError> {
        if let Some(ticket) = ticket {
            return Ok(ticket.to_string());
        }
        Ok(match (subject.kind, subject.id) {
            (SubjectKind::Topic, Some(id)) => format!("thread {id}"),
            (SubjectKind::Post, Some(id)) => {
                format!("thread {}", self.post(id)?.topic.unwrap_or(id))
            }
            _ => subject.to_string(),
        })
    }

    /// The open failed-twice alert about `role`, the oldest.
    pub(in crate::store) fn failing_alert(
        &self,
        role: &str,
    ) -> Result<Option<RoleAlert>, StoreError> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT {ROW} FROM role_alerts
                     WHERE kind = ?1 AND ended_at IS NULL AND substr(key, 1, length(?2)) = ?2
                     ORDER BY id LIMIT 1"
                ),
                params![AlertKind::ActivationFailed.word(), failed_prefix(role)],
                row_alert,
            )
            .optional()?)
    }

    /// Whether alert `id` counts `work` already.
    pub(in crate::store) fn alert_counts(&self, id: i64, work: &str) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM alert_work WHERE alert = ?1 AND work = ?2)",
            params![id, work],
            |row| row.get(0),
        )?)
    }

    /// How many pieces of work alert `id` counts.
    pub(in crate::store) fn alert_work_count(&self, id: i64) -> Result<i64, StoreError> {
        Ok(self.conn.query_row(
            "SELECT COUNT(DISTINCT work) FROM alert_work WHERE alert = ?1",
            [id],
            |row| row.get(0),
        )?)
    }

    /// The work alert `id` was raised for: its card says it already.
    pub(in crate::store) fn count_first_work(&self, id: i64, work: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO alert_work (alert, work, at) VALUES (?1, ?2, ?3)",
            params![id, work, self.now().0],
        )?;
        Ok(())
    }

    /// Add `work` to the open `alert`: `line` goes in its threads and its
    /// cards say the new count. No card and no push.
    pub(in crate::store) fn add_failed_work(
        &self,
        alert: &RoleAlert,
        work: &str,
        line: &str,
    ) -> Result<(), StoreError> {
        self.joined(|| {
            let line =
                self.keeping_hosts_of(crate::store::commitments::YARDD, || self.redacted(line));
            self.conn.execute(
                "INSERT INTO alert_work (alert, work, line, at) VALUES (?1, ?2, ?3, ?4)",
                params![alert.id, work, line, self.now().0],
            )?;
            self.say_count(alert)?;
            for root in self.alert_threads(alert)? {
                self.say_line(&root, &line)?;
            }
            Ok(())
        })
    }

    /// The roots of the threads of `alert`: the role's, the owner's card
    /// and the copies.
    fn alert_threads(&self, alert: &RoleAlert) -> Result<Vec<Post>, StoreError> {
        let mut ids: Vec<i64> = alert.post.into_iter().chain(alert.owner).collect();
        ids.extend(self.alert_copies(&alert.key)?);
        ids.dedup();
        ids.into_iter().map(|id| self.post(id)).collect()
    }

    fn say_line(&self, root: &Post, line: &str) -> Result<(), StoreError> {
        for part in parts(line, BODY_MAX_BYTES) {
            self.topic_event(root, None, part)?;
        }
        Ok(())
    }

    /// The lines of alert `id` in the owner's new card `card`.
    pub(super) fn replay_work(&self, id: i64, card: &Post) -> Result<(), StoreError> {
        let lines: Vec<String> = self
            .conn
            .prepare(
                "SELECT line FROM alert_work WHERE alert = ?1 AND line IS NOT NULL ORDER BY id",
            )?
            .query_map([id], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        for line in lines {
            self.say_line(card, &line)?;
        }
        Ok(())
    }

    /// Say in the cards of `alert`, once it counts more than one piece of
    /// work, how many it counts.
    fn say_count(&self, alert: &RoleAlert) -> Result<(), StoreError> {
        let count = self.alert_work_count(alert.id)?;
        if count < 2 {
            return Ok(());
        }
        let card: String = self.conn.query_row(
            "SELECT card FROM role_alerts WHERE id = ?1",
            [alert.id],
            |row| row.get(0),
        )?;
        let mut card: Card = serde_json::from_str(&card)?;
        let old = card.means.clone();
        let base = old.split("; ").next().unwrap_or_default();
        let new = format!(
            "{}; {} are affected.",
            base.trim_end_matches('.'),
            pieces(count)
        );
        if old.is_empty() || old == new {
            return Ok(());
        }
        card.means = new.clone();
        self.conn.execute(
            "UPDATE role_alerts SET card = ?2 WHERE id = ?1",
            params![alert.id, serde_json::to_string(&card)?],
        )?;
        for root in self.alert_threads(alert)? {
            self.conn.execute(
                "UPDATE posts SET body = replace(body, ?2, ?3), detail = replace(detail, ?2, ?3)
                 WHERE id = ?1",
                params![root.id, old, new],
            )?;
        }
        Ok(())
    }

    /// An activation of `role` ended well: each open failed-twice alert
    /// about it ends, and one it closed no longer blocks it.
    pub(crate) fn end_failing(&self, role: &str) -> Result<(), StoreError> {
        let prefix = failed_prefix(role);
        let keys: Vec<String> = self
            .conn
            .prepare(
                "SELECT DISTINCT key FROM role_alerts
                 WHERE kind = ?1 AND ended_at IS NULL AND substr(key, 1, length(?2)) = ?2",
            )?
            .query_map(params![AlertKind::ActivationFailed.word(), prefix], |row| {
                row.get(0)
            })?
            .collect::<Result<_, _>>()?;
        let line = format!("{} ran well again", Labels::marks().start(role));
        for key in keys {
            self.end_alerts(&key, &line)?;
        }
        self.conn.execute(
            "UPDATE role_alerts SET closed_by = NULL
             WHERE closed_by IS NOT NULL AND substr(key, 1, length(?1)) = ?1",
            [prefix],
        )?;
        Ok(())
    }

    /// When the latest ended failed-twice alert about `role` ended: the
    /// role's parks restart their clocks there (parks.md section 4). One
    /// that counts no work ended before alerts gathered any, or gave its
    /// work to an older one (`gather_failing`), and restarts nothing.
    pub(in crate::store) fn failing_ended(&self, role: &str) -> Result<Option<i64>, StoreError> {
        Ok(self.conn.query_row(
            "SELECT MAX(ended_at) FROM role_alerts
             WHERE kind = ?1 AND substr(key, 1, length(?2)) = ?2
               AND id IN (SELECT alert FROM alert_work)",
            params![AlertKind::ActivationFailed.word(), failed_prefix(role)],
            |row| row.get(0),
        )?)
    }

    /// Leave each role one open failed-twice alert, the oldest: a later one,
    /// raised before alerts gathered work, gives it its work and ends. No
    /// card and no push. Run inside one transaction.
    pub(super) fn gather_failing(&self) -> Result<(), StoreError> {
        for key in self.open_alert_keys(AlertKind::ActivationFailed)? {
            let Some(later) = self.open_alert(&key)? else {
                continue;
            };
            let Some(role) = key.split(' ').nth(1) else {
                continue;
            };
            let Some(oldest) = self.failing_alert(role)?.filter(|a| a.id != later.id) else {
                continue;
            };
            let was = match later.post.or(later.owner) {
                Some(post) => format!("; its own alert was P-{post}"),
                None => String::new(),
            };
            let works: Vec<String> = self
                .conn
                .prepare(
                    "SELECT work FROM alert_work WHERE alert = ?1 GROUP BY work ORDER BY MIN(id)",
                )?
                .query_map([later.id], |row| row.get(0))?
                .collect::<Result<_, _>>()?;
            for work in works {
                if self.alert_counts(oldest.id, &work)? {
                    continue;
                }
                let doing = match work.strip_prefix("thread ") {
                    Some(root) => format!("the thread P-{root}"),
                    None => work.clone(),
                };
                let line = format!("Also failed twice on {doing}, not restarted{was}.");
                self.add_failed_work(&oldest, &work, &line)?;
            }
            self.conn
                .execute("DELETE FROM alert_work WHERE alert = ?1", [later.id])?;
            let text = match oldest.post.or(oldest.owner) {
                Some(post) => format!("Counted on the role's open alert P-{post}."),
                None => "Counted on the role's open alert.".to_string(),
            };
            self.end_alerts(&key, &text)?;
        }
        Ok(())
    }

    /// Remind the holder of each failed-twice alert open for 60 minutes,
    /// once. The owner's card is made now when a role holds it, and is the
    /// reminder; else the owner's card gets one line that sends a push.
    /// Returns the cards made. Run inside one transaction.
    pub(super) fn remind_failing(&self) -> Result<Vec<Post>, StoreError> {
        let due: Vec<RoleAlert> = self
            .conn
            .prepare(&format!(
                "SELECT {ROW} FROM role_alerts
                 WHERE kind = ?1 AND ended_at IS NULL AND reminded_at IS NULL AND at <= ?2
                 ORDER BY id"
            ))?
            .query_map(
                params![
                    AlertKind::ActivationFailed.word(),
                    self.now().0 - REMIND_AFTER_MS
                ],
                row_alert,
            )?
            .collect::<Result<_, _>>()?;
        let mut cards = Vec::new();
        for alert in due {
            let text = format!(
                "{STILL_FAILING}{}",
                pieces(self.alert_work_count(alert.id)?.max(1))
            );
            match alert.owner {
                Some(owner) => {
                    let root = self.post(owner)?;
                    self.topic_event(&root, None, text)?;
                }
                None => cards.push(self.owner_card_of(alert.id, &format!("{text}."), None)?),
            }
            self.conn.execute(
                "UPDATE role_alerts SET reminded_at = ?2 WHERE id = ?1",
                params![alert.id, self.now().0],
            )?;
        }
        Ok(cards)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use super::{STILL_FAILING, parts};
    use crate::ports::clock::fake::FakeClock;
    use crate::store::alerts::{AlertKind, Raise};
    use crate::store::cards::Card;
    use crate::store::{NewPost, PostKind, Store, Subject, SubjectKind};
    use crate::types::{TicketId, Timestamp};

    /// A thread's root and a reply in it.
    fn thread(store: &Store) -> (i64, i64) {
        let new = |reply_to: Option<i64>| {
            let post = NewPost {
                sender: "owner".into(),
                addressee: reply_to.is_none().then(|| "surveyor".into()),
                kind: PostKind::Post,
                ticket: None,
                reply_to,
                body: "Look at this".into(),
            };
            store.new_post(&post).unwrap().id
        };
        let root = new(None);
        (root, new(Some(root)))
    }

    /// The owner's failed-twice alert about flywheel on `subject`.
    fn failed(store: &Store, subject: &str, ticket: Option<TicketId>) -> i64 {
        store
            .raise_alert(Raise {
                kind: AlertKind::ActivationFailed,
                key: format!("activation-failed flywheel {subject}"),
                card: Card {
                    first: format!("Flywheel failed twice on {subject}"),
                    means: "It waits.".into(),
                    act: vec!["Look at it.".into()],
                    controls: Vec::new(),
                    evidence: Vec::new(),
                    detail: None,
                    key: None,
                },
                ticket,
                subject: None,
                away: None,
            })
            .unwrap()
            .unwrap()
            .id
    }

    #[test]
    fn alerts_open_at_the_upgrade_become_one_that_is_reminded_and_counts_each_thread_once() {
        let path = crate::testing::temp_path("failed-alert-work-upgrade.db");
        let _ = std::fs::remove_file(&path);
        let clock = Arc::new(FakeClock::new(Timestamp(1_800_000_000_000)));
        let (first, later, root, ticket) = {
            let store = Store::open(&path, clock.clone()).unwrap();
            let (root, reply) = thread(&store);
            let ticket = crate::store::testing::ticket(&store, "one", &[]).id;
            // A key may name a reply; the work is its thread.
            let first = failed(&store, &format!("topic:{reply}"), None);
            let later = [
                failed(&store, "park:7", Some(ticket)),
                failed(&store, &format!("topic:{root}"), None),
                failed(&store, "improve", None),
            ];
            store
                .conn
                .execute_batch(
                    "DROP TABLE alert_work;
                     ALTER TABLE role_alerts DROP COLUMN reminded_at;
                     DELETE FROM migrations WHERE name = '202612221204_failed_alert_work';",
                )
                .unwrap();
            (first, later, root, ticket)
        };
        clock.advance(Duration::from_secs(30 * 60));
        let backups = crate::testing::temp_path("failed-alert-work-upgrade-backups");
        let store = Store::open_backed_up(&path, clock.clone(), &backups).unwrap();
        let lines = || -> Vec<String> {
            let replies = store.topic(first).unwrap().replies;
            replies.into_iter().map(|post| post.body).collect()
        };
        assert!(store.alert_owner_quiet(600).unwrap().is_empty());
        let alert = store.failing_alert("flywheel").unwrap().unwrap();
        assert_eq!(alert.post.or(alert.owner), Some(first));
        assert_eq!(
            store.open_alert_keys(AlertKind::ActivationFailed).unwrap(),
            std::slice::from_ref(&alert.key)
        );
        for post in later {
            assert!(!store.topic(post).unwrap().open, "P-{post}");
        }
        let joined = [
            format!(
                "Also failed twice on {ticket}, not restarted; its own alert was P-{}.",
                later[0]
            ),
            format!(
                "Also failed twice on improve, not restarted; its own alert was P-{}.",
                later[2]
            ),
        ];
        assert_eq!(lines(), joined, "no reminder before 60 minutes");
        assert_eq!(store.failing_ended("flywheel").unwrap(), None);
        // A later failure on the same thread is the same work.
        let subject = Subject::of(SubjectKind::Topic, Some(root));
        let work = store.alert_work_of(subject, None).unwrap();
        store.add_failed_work(&alert, &work, "Again.").unwrap();
        assert_eq!(store.alert_work_count(alert.id).unwrap(), 3);
        clock.advance(Duration::from_secs(30 * 60));
        for _ in 0..2 {
            assert!(store.alert_owner_quiet(600).unwrap().is_empty());
            let reminders: Vec<String> = lines()
                .into_iter()
                .filter(|line| line.starts_with(STILL_FAILING))
                .collect();
            assert_eq!(reminders, [format!("{STILL_FAILING}3 pieces of work")]);
        }
    }

    #[test]
    fn a_long_line_is_split_and_none_of_it_is_lost() {
        let text = format!("first\n{}\nlast", "é".repeat(20));
        let split = parts(&text, 16);
        assert!(split.iter().all(|part| part.len() <= 16), "{split:?}");
        assert_eq!(split.concat().replace('\n', ""), text.replace('\n', ""));
    }
}
