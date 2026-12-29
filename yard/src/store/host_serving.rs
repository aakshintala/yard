//! `host:<name>:serves_none` (`docs/design/parks.md`, section 1; D-820-1):
//! a connected host with free lanes that has served none of the repos with
//! ready tickets for [`SERVES_NONE_AFTER_MS`]. The dispatcher reads it each
//! tick; the store opens it with an alert to each host-alert role, and
//! closes it with nothing posted.

use rusqlite::params;

use super::posts::{NewPost, PostKind};
use super::{Store, StoreError};
use crate::types::Timestamp;

/// How long a host serves none of the ready repos before the condition
/// opens: longer than a worker's first heartbeat and repo scan. A constant,
/// not a setting (D-820-1).
pub(crate) const SERVES_NONE_AFTER_MS: i64 = 10 * 60 * 1000;

/// The condition a connected host waits on while it serves none of the
/// ready repos.
pub(crate) fn serves_none_condition(host: &str) -> String {
    format!("host:{host}:serves_none")
}

/// The host of a `host:<name>:serves_none` condition, or `None` for any
/// other. Its alert is the one [`Store::serves_none_open`] sends, so the
/// wait sweep passes it over.
pub(crate) fn serves_none_host(name: &str) -> Option<&str> {
    name.strip_prefix("host:")?.strip_suffix(":serves_none")
}

impl Store {
    /// Since when `host` has served none of the ready repos: `now` when it
    /// had not been marked, else the time kept, which survives a restart.
    pub(crate) fn serves_none_since(
        &self,
        host: &str,
        now: Timestamp,
    ) -> Result<Timestamp, StoreError> {
        let conn = &self.conn;
        conn.execute(
            "INSERT OR IGNORE INTO host_serves_none_since (host, since) VALUES (?1, ?2)",
            params![host, now.0],
        )?;
        let since = conn.query_row(
            "SELECT since FROM host_serves_none_since WHERE host = ?1",
            params![host],
            |row| row.get(0),
        )?;
        Ok(Timestamp(since))
    }

    /// Forget `host`'s mark: it serves a ready repo, or has no free lane.
    pub(crate) fn serves_none_clear(&self, host: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "DELETE FROM host_serves_none_since WHERE host = ?1",
            params![host],
        )?;
        Ok(())
    }

    /// Open `host`'s `serves_none` condition naming `detail` (as "Serves
    /// none of <repo> (no clone)"), and on the opening alone send the
    /// host-alert roles an alert naming the host, the repos and the reason, in
    /// one transaction. Returns whether it opened: a condition already open
    /// keeps its alert and sends none.
    pub(crate) fn serves_none_open(&self, host: &str, detail: &str) -> Result<bool, StoreError> {
        let name = serves_none_condition(host);
        self.joined(|| {
            let open = self
                .open_conditions()?
                .iter()
                .any(|condition| condition.name == name);
            self.condition_open(&name, Some(detail))?;
            if open {
                return Ok(false);
            }
            let body = format!(
                "Host {host} is connected with free lanes and has taken nothing for 10 \
                 minutes. {detail}.\n\nA repo with no clone needs one in the worker's \
                 `clones` directory and a worker restart; an `only_marked` host takes only \
                 tickets marked `host:{host}`."
            );
            for to in self.routing.alerts.host.names() {
                self.new_post(&NewPost {
                    sender: "yardd".to_string(),
                    addressee: Some(to.clone()),
                    kind: PostKind::Alert,
                    ticket: None,
                    reply_to: None,
                    body: body.clone(),
                })?;
            }
            Ok(true)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opening_alert_follows_configured_and_unset_host_routes() {
        for (roles, alerts, expected) in [
            (
                "[roles]\nstandup_chair = \"ops\"\n\n[roles.ops]\n\n[roles.pace]\n",
                "[alerts]\nhost = [\"ops\", \"pace\"]\n",
                vec!["ops", "pace"],
            ),
            (
                "[roles.ops]\nchief = true\nactivations = false\n",
                "",
                vec!["ops"],
            ),
            ("[roles.ops]\n", "", vec!["ops"]),
        ] {
            let text =
                crate::config::testing::only("yard.db", "ops") + "\n" + roles + "\n" + alerts;
            let config = crate::config::testing::parse(&text, std::path::Path::new("")).unwrap();
            let store = Store::in_memory(std::sync::Arc::new(
                crate::ports::clock::fake::FakeClock::new(Timestamp(1)),
            ))
            .unwrap()
            .with_routing(config.park_routing());
            assert!(
                store
                    .serves_none_open("box", "Serves none of repo (no clone)")
                    .unwrap()
            );
            assert!(
                !store
                    .serves_none_open("box", "Serves none of repo (no clone)")
                    .unwrap()
            );
            let posts = store.posts_since(Timestamp(0)).unwrap();
            let recipients: Vec<&str> = posts
                .iter()
                .filter(|p| p.kind == PostKind::Alert)
                .map(|p| p.addressee.as_str())
                .collect();
            assert_eq!(recipients, expected);
        }
    }

    #[test]
    fn the_since_time_is_kept_until_cleared() {
        let store = Store::in_memory(std::sync::Arc::new(
            crate::ports::clock::fake::FakeClock::new(Timestamp(1)),
        ))
        .unwrap();
        assert_eq!(
            store.serves_none_since("a", Timestamp(5)).unwrap(),
            Timestamp(5)
        );
        assert_eq!(
            store.serves_none_since("a", Timestamp(99)).unwrap(),
            Timestamp(5)
        );
        store.serves_none_clear("a").unwrap();
        assert_eq!(
            store.serves_none_since("a", Timestamp(99)).unwrap(),
            Timestamp(99)
        );
    }
}
