//! Dispatch stops (`docs/design/models.md`, amendment 2026-12-11): a step
//! (a pipeline node and a model entry) whose jobs on one host fail
//! `dispatch_stop_after` times in a row before any model turn, with the
//! same error, is stopped there. A pick on that host passes the entry over,
//! and the role `[alerts] host` names gets one alert. The stop is stored,
//! so it outlives a restart, and only `yard host resume` ends it.

use std::collections::BTreeMap;

use rusqlite::{OptionalExtension, params};
use serde::Serialize;
use serde_json::{Value, json};

use super::conditions::ResetFlag;
use super::posts::{NewPost, PostKind};
use super::{Store, StoreError};
use crate::types::Timestamp;

/// The longest error a stop keeps, in bytes.
const ERROR_MAX: usize = 300;

/// One stop in force, or one ended by a resume.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DispatchStop {
    pub id: i64,
    pub host: String,
    /// The pipeline node: `review`, `build`, ...
    pub node: String,
    /// The model entry, as a pick names it (`<model>[:<effort>]`).
    pub model: String,
    /// The error, ids and numbers stripped.
    pub error: String,
    /// The failures in a row that made the stop.
    pub count: u32,
    pub at: Timestamp,
    /// The alert post that told the role.
    pub alert: Option<i64>,
}

impl DispatchStop {
    /// The step as `yard host resume` takes it: `<node>:<model>`.
    pub fn step(&self) -> String {
        format!("{}:{}", self.node, self.model)
    }

    /// Why a pick passes the entry over.
    pub fn why(&self) -> String {
        stopped_why(&self.host, &self.error)
    }

    /// The line `yard status` prints.
    pub fn line(&self) -> String {
        format!(
            "dispatch stopped: {} on {} since {}, {} instant failures: {}",
            self.step(),
            self.host,
            super::format_at(self.at),
            self.count,
            self.error
        )
    }
}

/// What a pick says of an entry stopped on `host`, before the error.
pub const STOPPED: &str = "dispatch stopped on ";

/// Why a pick passes over an entry stopped on `host` for `error`.
pub fn stopped_why(host: &str, error: &str) -> String {
    format!("{STOPPED}{host} after repeated instant failures: {error}")
}

/// `text`'s first non-blank line with ids and numbers stripped: each word
/// holding a digit reads `#`. Two failures are the same error when this is
/// equal.
pub fn error_key(text: &str) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default();
    let words: Vec<&str> = line
        .split_whitespace()
        .map(|word| match word.chars().any(|c| c.is_ascii_digit()) {
            true => "#",
            false => word,
        })
        .collect();
    let mut key = words.join(" ");
    if key.len() > ERROR_MAX {
        let mut cut = ERROR_MAX;
        while !key.is_char_boundary(cut) {
            cut -= 1;
        }
        key.truncate(cut);
    }
    key
}

const ROW: &str = "id, host, node, model, error, count, at, alert";

fn row_stop(row: &rusqlite::Row<'_>) -> rusqlite::Result<DispatchStop> {
    Ok(DispatchStop {
        id: row.get(0)?,
        host: row.get(1)?,
        node: row.get(2)?,
        model: row.get(3)?,
        error: row.get(4)?,
        count: row.get(5)?,
        at: Timestamp(row.get(6)?),
        alert: row.get(7)?,
    })
}

impl Store {
    /// Count a job of `node` on `model` on `host` that failed before any
    /// model turn with `error`. The run of such failures goes on while the
    /// error is the same (by [`error_key`]) and starts again at one when it
    /// is not. At `after` in a row, the step is stopped on the host:
    /// `dispatch.stopped` is appended, the role `[alerts] host` names gets
    /// one alert, and the stop is returned. Nothing new while a stop of the
    /// step on the host is in force.
    pub fn dispatch_failed(
        &self,
        host: &str,
        node: &str,
        model: &str,
        error: &str,
        after: u32,
    ) -> Result<Option<DispatchStop>, StoreError> {
        let error = error_key(error);
        self.joined(|| {
            if self.dispatch_stop(host, node, model)?.is_some() {
                return Ok(None);
            }
            let before: Option<(String, u32)> = self
                .conn
                .query_row(
                    "SELECT error, count FROM dispatch_streaks
                     WHERE host = ?1 AND node = ?2 AND model = ?3",
                    params![host, node, model],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let count = match before {
                Some((was, count)) if was == error => count + 1,
                _ => 1,
            };
            if count < after.max(1) {
                self.conn.execute(
                    "INSERT INTO dispatch_streaks (host, node, model, error, count)
                     VALUES (?1, ?2, ?3, ?4, ?5)
                     ON CONFLICT (host, node, model) DO UPDATE SET error = ?4, count = ?5",
                    params![host, node, model, error, count],
                )?;
                return Ok(None);
            }
            self.dispatch_went_on(host, node, model)?;
            let at = self.now();
            self.conn.execute(
                "INSERT INTO dispatch_stops (host, node, model, error, count, at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![host, node, model, error, count, at.0],
            )?;
            let id = self.conn.last_insert_rowid();
            self.append_dispatch_event(
                "dispatch.stopped",
                &json!({
                    "host": host, "node": node, "model": model,
                    "error": error, "count": count,
                }),
            )?;
            let role = self.routing.alerts.host.clone();
            let body = format!(
                "Dispatch stopped: {node}:{model} on {host}. {count} {node} jobs in a row \
                 failed there before any model turn, with the same error: {error}\n\n\
                 Tickets at that step wait (`dispatch_stopped`), hold no lane and may be \
                 placed on another host. Other steps and hosts run on. Fix the cause, then \
                 `yard host resume {host} {node}:{model}`."
            );
            // The alert's subject is the configured host, which the resume
            // names: the post redactor's host mask would hide it.
            self.keep_hosts.set(true);
            let _reset = ResetFlag(&self.keep_hosts);
            let post = self.new_post(&NewPost {
                sender: "yardd".to_string(),
                addressee: Some(role),
                kind: PostKind::Alert,
                ticket: None,
                reply_to: None,
                body,
            })?;
            self.conn.execute(
                "UPDATE dispatch_stops SET alert = ?2 WHERE id = ?1",
                params![id, post.id],
            )?;
            Ok(self.dispatch_stop(host, node, model)?)
        })
    }

    /// A job of `node` on `model` on `host` succeeded, or failed after a
    /// model turn: the run of instant failures ends.
    pub fn dispatch_went_on(&self, host: &str, node: &str, model: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "DELETE FROM dispatch_streaks WHERE host = ?1 AND node = ?2 AND model = ?3",
            params![host, node, model],
        )?;
        Ok(())
    }

    /// The stop of `node` on `model` on `host` in force, if any.
    pub fn dispatch_stop(
        &self,
        host: &str,
        node: &str,
        model: &str,
    ) -> Result<Option<DispatchStop>, StoreError> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT {ROW} FROM dispatch_stops
                     WHERE host = ?1 AND node = ?2 AND model = ?3 AND resumed_at IS NULL"
                ),
                params![host, node, model],
                row_stop,
            )
            .optional()?)
    }

    /// Every stop in force, oldest first.
    pub fn dispatch_stops(&self) -> Result<Vec<DispatchStop>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {ROW} FROM dispatch_stops WHERE resumed_at IS NULL ORDER BY id"
        ))?;
        let rows = statement
            .query_map([], row_stop)?
            .collect::<Result<_, _>>()?;
        Ok(rows)
    }

    /// The model entries of `node` stopped on `host`, each with why a pick
    /// passes it over.
    pub fn dispatch_stopped(
        &self,
        host: &str,
        node: &str,
    ) -> Result<BTreeMap<String, String>, StoreError> {
        Ok(self
            .dispatch_stops()?
            .into_iter()
            .filter(|stop| stop.host == host && stop.node == node)
            .map(|stop| (stop.model.clone(), stop.why()))
            .collect())
    }

    /// End the stops on `host` that `step` names, as `by`: `<node>:<model>`
    /// names one, `<node>` every model of the node. Appends
    /// `dispatch.resumed` for each; refused when none is in force.
    pub fn resume_dispatch(
        &self,
        host: &str,
        step: &str,
        by: &str,
    ) -> Result<Vec<DispatchStop>, StoreError> {
        let (node, model) = match step.split_once(':') {
            Some((node, model)) => (node, Some(model)),
            None => (step, None),
        };
        self.joined(|| {
            let ended: Vec<DispatchStop> = self
                .dispatch_stops()?
                .into_iter()
                .filter(|stop| {
                    stop.host == host
                        && stop.node == node
                        && model.is_none_or(|model| stop.model == model)
                })
                .collect();
            if ended.is_empty() {
                let open: Vec<String> = self
                    .dispatch_stops()?
                    .iter()
                    .map(|stop| format!("{} {}", stop.host, stop.step()))
                    .collect();
                let open = match open.is_empty() {
                    true => "none is".to_string(),
                    false => format!("those in force: {}", open.join(", ")),
                };
                return Err(StoreError::NoDispatchStop(format!(
                    "no dispatch stop of {step} on {host} is in force; {open}"
                )));
            }
            let now = self.now();
            for stop in &ended {
                self.conn.execute(
                    "UPDATE dispatch_stops SET resumed_by = ?2, resumed_at = ?3 WHERE id = ?1",
                    params![stop.id, by, now.0],
                )?;
                self.dispatch_went_on(&stop.host, &stop.node, &stop.model)?;
                self.append_dispatch_event(
                    "dispatch.resumed",
                    &json!({
                        "host": stop.host, "node": stop.node, "model": stop.model, "by": by,
                    }),
                )?;
            }
            Ok(ended)
        })
    }

    /// Every dispatch event, oldest first, as `(name, payload)`.
    pub fn dispatch_events(&self) -> Result<Vec<(String, Value)>, StoreError> {
        let mut statement = self
            .conn
            .prepare("SELECT name, payload FROM dispatch_events ORDER BY seq")?;
        let rows = statement
            .query_map([], |row| {
                let payload: String = row.get(1)?;
                Ok((
                    row.get(0)?,
                    serde_json::from_str(&payload).unwrap_or(Value::Null),
                ))
            })?
            .collect::<Result<_, _>>()?;
        Ok(rows)
    }

    fn append_dispatch_event(&self, name: &str, payload: &Value) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO dispatch_events (name, payload, at) VALUES (?1, ?2, ?3)",
            params![name, payload.to_string(), self.now().0],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::posts::PostFilter;
    use crate::store::testing::store;

    fn alerts(store: &Store) -> Vec<String> {
        store
            .read_posts(&PostFilter {
                addressee: "switchyard",
                after: 0,
                kind: None,
                open_questions: false,
            })
            .unwrap()
            .into_iter()
            .filter(|post| post.sender == "yardd" && post.kind == PostKind::Alert)
            .map(|post| post.body)
            .collect()
    }

    #[test]
    fn an_error_is_its_first_line_with_ids_and_numbers_stripped() {
        assert_eq!(
            error_key("\n this host refuses harness fiber: job-123 is not started\nmore"),
            "this host refuses harness fiber: # is not started"
        );
        assert_eq!(
            error_key("this host refuses harness fiber: job-9 is not started"),
            error_key("this host refuses harness fiber: job-4410 is not started")
        );
        assert_ne!(
            error_key("this host refuses harness fiber"),
            error_key("this host refuses harness codex")
        );
    }

    /// Five identical instant failures stop the step on the host and raise
    /// one alert; the stop holds across a restart of the count and nothing
    /// but a resume ends it, after which a new stop raises a new alert.
    #[test]
    fn five_in_a_row_stop_the_step_once_and_a_resume_ends_it() {
        let (store, _) = store();
        let refused = |n: u32| format!("this host refuses harness fiber: job-{n} is not started");
        for n in 1..5 {
            let stop = store
                .dispatch_failed("box", "review", "m-1", &refused(n), 5)
                .unwrap();
            assert_eq!(stop, None, "failure {n}");
        }
        let stop = store
            .dispatch_failed("box", "review", "m-1", &refused(5), 5)
            .unwrap()
            .expect("the fifth stops it");
        assert_eq!(stop.step(), "review:m-1");
        assert_eq!(stop.count, 5);
        let sent = alerts(&store);
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert!(
            sent[0].contains("this host refuses harness fiber"),
            "{}",
            sent[0]
        );
        assert!(
            sent[0].contains("yard host resume box review:m-1"),
            "{}",
            sent[0]
        );
        // More failures while stopped raise nothing more.
        for n in 6..12 {
            assert_eq!(
                store
                    .dispatch_failed("box", "review", "m-1", &refused(n), 5)
                    .unwrap(),
                None
            );
        }
        assert_eq!(alerts(&store).len(), 1);
        // Only that host, node and model are stopped.
        let stopped = store.dispatch_stopped("box", "review").unwrap();
        assert_eq!(stopped.keys().collect::<Vec<_>>(), ["m-1"]);
        assert!(stopped["m-1"].starts_with(STOPPED), "{}", stopped["m-1"]);
        assert!(
            store
                .dispatch_stopped("other", "review")
                .unwrap()
                .is_empty()
        );
        assert!(store.dispatch_stopped("box", "build").unwrap().is_empty());

        let ended = store
            .resume_dispatch("box", "review:m-1", "flywheel")
            .unwrap();
        assert_eq!(ended.len(), 1);
        assert!(store.dispatch_stops().unwrap().is_empty());
        assert!(
            store
                .resume_dispatch("box", "review:m-1", "flywheel")
                .is_err()
        );
        let names: Vec<String> = store
            .dispatch_events()
            .unwrap()
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        assert_eq!(names, ["dispatch.stopped", "dispatch.resumed"]);

        // A stop after the resume raises a new alert.
        for n in 1..=5 {
            store
                .dispatch_failed("box", "review", "m-1", &refused(n), 5)
                .unwrap();
        }
        assert_eq!(alerts(&store).len(), 2);
    }

    /// A different error, or a job that went on, starts the count again.
    #[test]
    fn a_different_error_or_a_success_resets_the_count() {
        let (store, _) = store();
        for _ in 0..4 {
            store
                .dispatch_failed("box", "fix", "m", "error a", 5)
                .unwrap();
        }
        store
            .dispatch_failed("box", "fix", "m", "error b", 5)
            .unwrap();
        for _ in 0..3 {
            store
                .dispatch_failed("box", "fix", "m", "error a", 5)
                .unwrap();
        }
        store.dispatch_went_on("box", "fix", "m").unwrap();
        for _ in 0..4 {
            assert_eq!(
                store
                    .dispatch_failed("box", "fix", "m", "error a", 5)
                    .unwrap(),
                None
            );
        }
        assert!(store.dispatch_stops().unwrap().is_empty());
        assert!(alerts(&store).is_empty());
    }
}
