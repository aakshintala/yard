//! The per-repo idle issue-sync gate.
//!
//! An observer connection sees commits made by every store connection. Its
//! version is read before work starts, so even a concurrent commit is seen on
//! the following pass. A failed or incomplete pass never earns a mark.
//!
//! The gate only saves opening the store while nothing at all is committed.
//! What a pass publishes comes from the store's own marks of changed tickets
//! (`store/src/store/issue_sync.rs`), so a pass woken by an unrelated commit
//! reads no ticket.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use crate::config::Config;
use rusqlite::{Connection, OpenFlags};

#[derive(Default)]
pub(in crate::service) struct Idle {
    observer: Option<(PathBuf, Connection)>,
    config: Option<Arc<Config>>,
    last: Option<i64>,
    sequence: u64,
}

impl Idle {
    /// Whether the gate has run under this very `config`. It has not after a
    /// restart or a reload, when every linked ticket is compared once.
    pub(super) fn holds(&self, config: &Arc<Config>) -> bool {
        self.config
            .as_ref()
            .is_some_and(|held| Arc::ptr_eq(held, config))
    }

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

    /// Start a pass, invalidating any older in-flight pass's right to mark.
    fn begin(&mut self, poll: bool, version: i64) -> Option<(u64, i64)> {
        if !poll && self.last == Some(version) {
            return None;
        }
        self.last = None;
        self.sequence = self.sequence.wrapping_add(1);
        Some((self.sequence, version))
    }

    fn finish(&mut self, token: (u64, i64), success: bool) {
        if !success {
            // A failed overlapping pass must also invalidate a newer pass.
            self.last = None;
            self.sequence = self.sequence.wrapping_add(1);
        } else if self.sequence == token.0 {
            self.last = Some(token.1);
        }
    }

    /// The lock protects only the marker and mark, never the GitHub work.
    pub(in crate::service) fn run_shared<E>(
        gate: &Mutex<Self>,
        poll: bool,
        marker: impl FnOnce(&mut Self) -> Result<i64, E>,
        publish: impl FnOnce() -> Result<bool, E>,
    ) -> Result<(), E> {
        let token = {
            let mut idle = gate.lock().unwrap_or_else(|e| e.into_inner());
            let version = match marker(&mut idle) {
                Ok(version) => version,
                Err(error) => {
                    idle.last = None;
                    idle.sequence = idle.sequence.wrapping_add(1);
                    return Err(error);
                }
            };
            let Some(token) = idle.begin(poll, version) else {
                return Ok(());
            };
            token
        };
        // Dropping on an error or panic invalidates any overlapping mark.
        let mut pass = Pass {
            gate,
            token,
            success: false,
        };
        let result = publish();
        pass.success = matches!(result, Ok(true));
        result.map(|_| ())
    }

    /// Exercise the same marking rules without a shared gate in unit tests.
    #[cfg(test)]
    pub(in crate::service) fn run<E>(
        &mut self,
        poll: bool,
        marker: impl FnOnce() -> Result<i64, E>,
        publish: impl FnOnce() -> Result<bool, E>,
    ) -> Result<(), E> {
        let version = marker()?;
        let Some(token) = self.begin(poll, version) else {
            return Ok(());
        };
        let result = publish();
        self.finish(token, matches!(result, Ok(true)));
        result.map(|_| ())
    }
}

struct Pass<'a> {
    gate: &'a Mutex<Idle>,
    token: (u64, i64),
    success: bool,
}

impl Drop for Pass<'_> {
    fn drop(&mut self) {
        self.gate
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .finish(self.token, self.success);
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
        sync(); // Record the first pass taking away the ticket's mark.
        let settled = calls.get();
        sync();
        assert_eq!(calls.get(), settled, "must be idle before a rename");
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
        sync(); // Record publish's own set_published write.
        let settled = calls.get();
        sync();
        assert_eq!(calls.get(), settled, "must be idle before changing a label");
        store.label(id, "bug", false).unwrap();
        sync();
        assert_eq!(calls.get(), settled + 1, "the label wakes publishing");
        assert!(
            github
                .issue(IssueNumber(1))
                .unwrap()
                .labels
                .contains(&"bug".to_string())
        );
        sync(); // Record publish's own set_published write.
        let settled = calls.get();
        sync();
        assert_eq!(calls.get(), settled, "must be idle before adding a post");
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
        assert_eq!(calls.get(), settled + 1, "the post wakes publishing");
    }

    #[test]
    fn unrelated_post_does_not_read_unchanged_ticket_bodies() {
        use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
        use std::sync::atomic::{AtomicUsize, Ordering};

        let _ = crate::store::testing::store();
        let dir = crate::testing::temp_path("issue-sync-unrelated-post");
        std::fs::create_dir_all(&dir).unwrap();
        crate::testing::remove_at_exit(&dir);
        let config =
            Arc::new(Config::parse(&crate::config::testing::full("yard.db"), &dir).unwrap());
        let mut store = Store::open_configured(&config, Arc::new(SystemClock)).unwrap();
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
        store.close_ticket(id).unwrap();
        let github = FakeCodeHost::new();
        let mut idle = Idle::default();
        let version = idle.observe(config.clone()).unwrap();
        idle.run(
            false,
            || Ok::<_, crate::sync::SyncError>(version),
            || {
                crate::sync::publish(&store, &config, &github, repo, &|s| Ok(s.to_string()))?;
                Ok(true)
            },
        )
        .unwrap();
        store
            .new_post(&NewPost {
                sender: "surveyor".into(),
                addressee: Some("owner".into()),
                kind: PostKind::Post,
                ticket: Some(id),
                reply_to: None,
                body: "Unrelated update".into(),
            })
            .unwrap();
        let reads = Arc::new(AtomicUsize::new(0));
        let counted = reads.clone();
        crate::store::testing::connection_mut(&mut store)
            .authorizer(Some(move |ctx: AuthContext<'_>| {
                if let AuthAction::Read {
                    table_name: "tickets",
                    column_name: "body",
                } = ctx.action
                {
                    counted.fetch_add(1, Ordering::Relaxed);
                }
                Authorization::Allow
            }))
            .unwrap();
        let version = idle.observe(config.clone()).unwrap();
        idle.run(
            false,
            || Ok::<_, crate::sync::SyncError>(version),
            || {
                crate::sync::publish(&store, &config, &github, repo, &|s| Ok(s.to_string()))?;
                Ok(true)
            },
        )
        .unwrap();
        assert_eq!(
            reads.load(Ordering::Relaxed),
            0,
            "unchanged ticket bodies must not be read after an unrelated post"
        );
    }

    /// A reload, like a restart, compares every linked ticket once: one with
    /// no record of what was written gets it, which no mark asks for.
    #[test]
    fn a_reloaded_config_compares_every_linked_ticket_once() {
        use super::super::*;

        let (_, _) = crate::store::testing::store();
        let dir = crate::testing::temp_path("issue-sync-reload");
        std::fs::create_dir_all(&dir).unwrap();
        crate::testing::remove_at_exit(&dir);
        let config = || Config::parse(&crate::config::testing::full("yard.db"), &dir).unwrap();
        let store = Store::open_configured(&config(), Arc::new(SystemClock)).unwrap();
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
        let shared = Shared::new(1);
        let lanes = |config: Config| LiveLanes {
            config: config.into(),
            yard: PathBuf::from("yard"),
            workers: Arc::new(Workers::default()),
            tokens: TokenCache::default(),
            lane_tokens: LaneTokens::default(),
        };
        let forget = || {
            crate::store::testing::execute(&store, "DELETE FROM issue_published", []);
        };
        let running = lanes(config());
        running.sync_issues(repo, false, &shared).unwrap();
        assert!(store.published(id).unwrap().is_some());
        forget();
        running.sync_issues(repo, false, &shared).unwrap();
        assert!(store.published(id).unwrap().is_none());
        lanes(config()).sync_issues(repo, false, &shared).unwrap();
        assert!(store.published(id).unwrap().is_some());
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
    fn foreground_sync_does_not_wait_for_an_inflight_poll_and_failure_is_retried() {
        use std::sync::mpsc;
        use std::time::Duration;

        let gate = Arc::new(Mutex::new(Idle::default()));
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let (foreground_tx, foreground_rx) = mpsc::channel();
        let poll_gate = gate.clone();
        let poll = std::thread::spawn(move || {
            Idle::run_shared(
                &poll_gate,
                true,
                |_| Ok::<_, ()>(1),
                || {
                    started_tx.send(()).unwrap();
                    release_rx.recv().unwrap();
                    Err::<bool, ()>(())
                },
            )
        });
        started_rx.recv().unwrap();
        let foreground_gate = gate.clone();
        let foreground = std::thread::spawn(move || {
            Idle::run_shared(
                &foreground_gate,
                false,
                |_| Ok::<_, ()>(1),
                || {
                    foreground_tx.send(()).unwrap();
                    Ok(true)
                },
            )
            .unwrap();
        });
        let completed_without_poll = foreground_rx.recv_timeout(Duration::from_secs(2)).is_ok();
        release_tx.send(()).unwrap();
        assert!(poll.join().unwrap().is_err());
        foreground.join().unwrap();
        assert!(
            completed_without_poll,
            "foreground publishing waited for the poll"
        );
        let mut retried = false;
        Idle::run_shared(
            &gate,
            false,
            |_| Ok::<_, ()>(1),
            || {
                retried = true;
                Ok(true)
            },
        )
        .unwrap();
        assert!(
            retried,
            "an overlapping failure must invalidate a successful mark"
        );
    }

    #[test]
    fn observer_waits_for_a_brief_exclusive_store_lock() {
        use std::sync::mpsc;
        use std::time::Duration;

        let _ = crate::store::testing::store();
        let dir = crate::testing::temp_path("issue-observer-lock");
        std::fs::create_dir_all(&dir).unwrap();
        crate::testing::remove_at_exit(&dir);
        let config =
            Arc::new(Config::parse(&crate::config::testing::full("yard.db"), &dir).unwrap());
        drop(Store::open_configured(&config, Arc::new(SystemClock)).unwrap());
        let writer = Connection::open(&config.database).unwrap();
        writer
            .pragma_update(None, "journal_mode", "DELETE")
            .unwrap();
        let mut idle = Idle::default();
        idle.observe(config.clone()).unwrap();
        writer.execute_batch("BEGIN EXCLUSIVE").unwrap();
        let (started_tx, started_rx) = mpsc::channel();
        let (result_tx, result_rx) = mpsc::channel();
        let observer = std::thread::spawn(move || {
            started_tx.send(()).unwrap();
            result_tx.send(idle.observe(config)).unwrap();
        });
        started_rx.recv().unwrap();
        let early = result_rx.recv_timeout(Duration::from_millis(200));
        writer.execute_batch("COMMIT").unwrap();
        let result = match early {
            Ok(result) => result,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                result_rx.recv_timeout(Duration::from_secs(4)).unwrap()
            }
            Err(error) => panic!("observer stopped: {error}"),
        };
        observer.join().unwrap();
        assert!(
            result.is_ok(),
            "observer failed on a brief store lock: {result:?}"
        );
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
