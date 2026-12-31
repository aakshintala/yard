//! The per-repo idle issue-sync gate.
//!
//! An observer connection sees commits made by every store connection. Its
//! version is read before work starts, so even a concurrent commit is seen on
//! the following pass. A failed or incomplete pass never earns a mark.

use std::path::PathBuf;
use std::sync::Arc;

use crate::config::Config;
use rusqlite::{Connection, OpenFlags};

#[derive(Default)]
pub(in crate::service) struct Idle {
    observer: Option<(PathBuf, Connection)>,
    config: Option<Arc<Config>>,
    last: Option<i64>,
}

impl Idle {
    /// Read the version on a dedicated connection, never one that writes.
    pub(super) fn observe(&mut self, config: Arc<Config>) -> rusqlite::Result<i64> {
        if self
            .config
            .as_ref()
            .is_none_or(|old| !Arc::ptr_eq(old, &config))
        {
            self.last = None;
            self.config = Some(config.clone());
        }
        if self
            .observer
            .as_ref()
            .is_none_or(|(path, _)| *path != config.database)
        {
            self.last = None;
            self.observer = Some((
                config.database.clone(),
                Connection::open_with_flags(&config.database, OpenFlags::SQLITE_OPEN_READ_ONLY)?,
            ));
        }
        let result = match &self.observer {
            Some((_, connection)) => {
                connection.pragma_query_value(None, "data_version", |row| row.get(0))
            }
            None => Err(rusqlite::Error::InvalidQuery),
        };
        if result.is_err() {
            self.last = None;
            self.observer = None;
        }
        result
    }

    /// Publish if the store changed or a poll is due. `false` means there
    /// remains pending work (such as a filing held by another lease).
    pub(in crate::service) fn run<E>(
        &mut self,
        poll: bool,
        marker: impl FnOnce() -> Result<i64, E>,
        publish: impl FnOnce() -> Result<bool, E>,
    ) -> Result<(), E> {
        let version = match marker() {
            Ok(version) => version,
            Err(error) => {
                self.last = None;
                return Err(error);
            }
        };
        if !poll && self.last == Some(version) {
            return Ok(());
        }
        self.last = None;
        if publish()? {
            self.last = Some(version);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::StoreConfig;
    use crate::ports::clock::SystemClock;
    use crate::ports::github::{Issue, fake::FakeCodeHost};
    use crate::store::{NewPost, NewTicket, PostKind, Published, Store, TicketEdit, TicketKind};
    use crate::types::{IssueNumber, Tier};
    use std::cell::{Cell, RefCell};

    #[test]
    fn observer_detects_real_store_changes_and_publishes_them() {
        let _ = crate::store::testing::store();
        let dir = crate::testing::temp_path("issue-sync-mark");
        std::fs::create_dir_all(&dir).unwrap();
        crate::testing::remove_at_exit(&dir);
        let text = crate::config::testing::full("yard.db").replacen(
            "[repos.\"example/widgets\"]\n",
            "[repos.\"example/widgets\"]\nlabels = [\"bug\"]\n",
            1,
        );
        let config = Arc::new(Config::parse(&text, &dir).unwrap());
        let store = Store::open_configured(&config, Arc::new(SystemClock)).unwrap();
        let repo = "example/widgets";
        let id = store
            .new_ticket(&NewTicket {
                github_issue: Some(IssueNumber(1)),
                repo: repo.into(),
                title: "Original".into(),
                body: "Body".into(),
                kind: TicketKind::Task,
                internal: false,
                blocked_by: vec![],
                tier: Tier::default(),
            })
            .unwrap()
            .id;
        store
            .set_published(
                id,
                &Published {
                    title: "Original".into(),
                    body: "Body".into(),
                    labels: vec![],
                    milestone: None,
                },
            )
            .unwrap();
        let github = FakeCodeHost::new();
        github.add_issue(Issue {
            number: IssueNumber(1),
            title: "Original".into(),
            body: "Body".into(),
            labels: vec![],
            milestone: None,
            author: "member".into(),
        });
        let idle = RefCell::new(Idle::default());
        let calls = Cell::new(0);
        let sync = || {
            let mut idle = idle.borrow_mut();
            let version = idle.observe(config.clone()).unwrap();
            idle.run(
                false,
                || Ok(version),
                || -> Result<bool, crate::sync::SyncError> {
                    calls.set(calls.get() + 1);
                    crate::sync::publish(&store, &config, &github, repo, &|s| Ok(s.to_string()))?;
                    Ok(true)
                },
            )
            .unwrap();
        };
        sync();
        sync();
        assert_eq!(calls.get(), 1);
        store
            .edit_ticket(
                id,
                &TicketEdit {
                    at: Some(store.ticket(id).unwrap().revision),
                    title: Some("Renamed"),
                    body: None,
                    by: "surveyor",
                    running: false,
                },
            )
            .unwrap();
        sync();
        assert_eq!(github.issue(IssueNumber(1)).unwrap().title, "Renamed");
        store.label(id, "bug", false).unwrap();
        sync();
        assert!(
            github
                .issue(IssueNumber(1))
                .unwrap()
                .labels
                .contains(&"bug".to_string())
        );
        store
            .new_post(&NewPost {
                sender: "surveyor".into(),
                addressee: Some("owner".into()),
                kind: PostKind::Post,
                ticket: Some(id),
                reply_to: None,
                body: "Update".into(),
            })
            .unwrap();
        sync();
        assert_eq!(calls.get(), 4);
    }

    #[test]
    fn idle_sync_skips_publish_but_changes_are_seen() {
        let generation = Cell::new(0);
        let source = RefCell::new(String::new());
        let written = RefCell::new(Vec::new());
        let idle = RefCell::new(Idle::default());
        let sync = || {
            idle.borrow_mut()
                .run(
                    false,
                    || Ok::<_, ()>(generation.get()),
                    || {
                        written.borrow_mut().push(source.borrow().clone());
                        Ok(true)
                    },
                )
                .unwrap()
        };
        sync();
        sync();
        assert_eq!(*written.borrow(), vec![""]);
        for change in ["ticket", "label", "post"] {
            *source.borrow_mut() = change.to_string();
            generation.set(generation.get() + 1);
            sync();
        }
        assert_eq!(*written.borrow(), vec!["", "ticket", "label", "post"]);
        idle.borrow_mut()
            .run(
                true,
                || Ok::<_, ()>(generation.get()),
                || {
                    written.borrow_mut().push("poll".into());
                    Ok(true)
                },
            )
            .unwrap();
        assert_eq!(written.borrow().last().unwrap(), "poll");
    }

    #[test]
    fn concurrent_write_and_incomplete_work_are_revisited() {
        let mut idle = Idle::default();
        let version = Cell::new(1);
        idle.run(
            false,
            || Ok::<_, ()>(version.get()),
            || {
                version.set(2);
                Ok(true)
            },
        )
        .unwrap();
        let mut calls = 0;
        idle.run(
            false,
            || Ok::<_, ()>(version.get()),
            || {
                calls += 1;
                Ok(false)
            },
        )
        .unwrap();
        idle.run(
            false,
            || Ok::<_, ()>(version.get()),
            || {
                calls += 1;
                Ok(true)
            },
        )
        .unwrap();
        assert_eq!(calls, 2);
    }

    #[test]
    fn failed_write_is_retried() {
        let mut idle = Idle::default();
        assert_eq!(
            idle.run(false, || Ok(1), || Err::<bool, _>("write failed")),
            Err("write failed")
        );
        let mut retried = false;
        idle.run(
            false,
            || Ok::<_, &str>(1),
            || {
                retried = true;
                Ok(true)
            },
        )
        .unwrap();
        assert!(retried);
    }
}
