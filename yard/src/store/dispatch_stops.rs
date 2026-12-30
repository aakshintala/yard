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

use super::posts::{NewPost, PostKind};
use super::{Store, StoreError};
use crate::types::{JobId, Timestamp};

/// The longest error a stop shows, in bytes.
const ERROR_MAX: usize = 300;

/// One stop in force, or one ended by a resume.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DispatchStop {
    pub(crate) id: i64,
    pub host: String,
    /// The pipeline node: `review`, `build`, ...
    pub node: String,
    /// The model entry, as a pick names it (`<model>[:<effort>]`).
    pub model: String,
    /// The error, ids and numbers stripped.
    pub error: String,
    /// The failures in a row that made the stop.
    pub(crate) count: u32,
    pub(crate) at: Timestamp,
    /// The alert post that told the role.
    pub(crate) alert: Option<i64>,
}

impl DispatchStop {
    /// The step as `yard host resume` takes it: `<node>:<model>`.
    pub fn step(&self) -> String {
        format!("{}:{}", self.node, self.model)
    }

    /// Why a pick passes the entry over.
    pub(crate) fn why(&self) -> String {
        stopped_why(&self.host, &self.error)
    }

    /// The line `yard status` prints.
    pub(crate) fn line(&self) -> String {
        format!(
            "dispatch stopped: {} on {} since {}, {} instant failures: {}",
            self.step(),
            self.host,
            super::shown_at(self.at),
            self.count,
            self.error
        )
    }
}

/// What a pick says of an entry stopped on `host`, before the error.
pub(crate) const STOPPED: &str = "dispatch stopped on ";

/// Why a pick passes over an entry stopped on `host` for `error`.
pub(crate) fn stopped_why(host: &str, error: &str) -> String {
    format!("{STOPPED}{host} after repeated instant failures: {error}")
}

/// `text` with its ids and numbers stripped: each run of digits reads `#`,
/// and so does a word that is a hex id (6 or more hex digits and dashes
/// holding a digit), whose letters would otherwise tell two ids apart. The
/// text is kept whole, its lines joined by one space.
/// Two failures are the same error when this is equal.
pub(crate) fn error_key(text: &str) -> String {
    let mut key = String::new();
    for word in text.split_whitespace() {
        if !key.is_empty() {
            key.push(' ');
        }
        let trimmed = word.trim_matches(|c: char| !c.is_ascii_alphanumeric());
        let id = trimmed.len() >= 6
            && trimmed.chars().any(|c| c.is_ascii_digit())
            && trimmed.chars().all(|c| c.is_ascii_hexdigit() || c == '-');
        match id {
            true => key.push_str(&word.replace(trimmed, "#")),
            false => {
                let mut digits = false;
                for c in word.chars() {
                    match (c.is_ascii_digit(), digits) {
                        (true, true) => {}
                        (true, false) => key.push('#'),
                        (false, _) => key.push(c),
                    }
                    digits = c.is_ascii_digit();
                }
            }
        }
    }
    key
}

/// What a stop shows of an error: the first line of its key's text, cut to
/// [`ERROR_MAX`].
fn error_shown(text: &str) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default();
    let mut shown = error_key(line);
    cut(&mut shown, ERROR_MAX);
    shown
}

/// `text` cut to at most `max` bytes, on a char boundary.
fn cut(text: &mut String, max: usize) {
    if text.len() > max {
        let mut at = max;
        while !text.is_char_boundary(at) {
            at -= 1;
        }
        text.truncate(at);
    }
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
    /// Count `job`, of `node` on `model` on `host`, that failed before any
    /// model turn with `error`. The run of such failures goes on while the
    /// whole error is the same (by [`error_key`]) and starts again at one
    /// when it is not. At `after` in a row, the step is stopped on the host:
    /// `dispatch.stopped` is appended, the role `[alerts] host` names gets
    /// one alert, and the stop is returned. Nothing new while a stop of the
    /// step on the host is in force, or for a job already counted in the run
    /// (however many other jobs were counted since).
    pub fn dispatch_failed(
        &self,
        host: &str,
        node: &str,
        model: &str,
        job: JobId,
        error: &str,
        after: u32,
    ) -> Result<Option<DispatchStop>, StoreError> {
        let (key, error) = (error_key(error), error_shown(error));
        self.joined(|| {
            if self.dispatch_stop(host, node, model)?.is_some() {
                return Ok(None);
            }
            let before: Option<(String, String, u32)> = self
                .conn
                .query_row(
                    "SELECT key, jobs, count FROM dispatch_streaks
                     WHERE host = ?1 AND node = ?2 AND model = ?3",
                    params![host, node, model],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            // The ids of the jobs counted in the run this failure is part of.
            let (count, jobs) = match before {
                Some((was, jobs, count)) if was == key => {
                    if jobs.split(',').any(|counted| counted == job.0.to_string()) {
                        return Ok(None);
                    }
                    (count + 1, format!("{jobs},{}", job.0))
                }
                _ => (1, job.0.to_string()),
            };
            if count < after.max(1) {
                self.conn.execute(
                    "INSERT INTO dispatch_streaks (host, node, model, key, error, job, jobs, count)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                     ON CONFLICT (host, node, model)
                     DO UPDATE SET key = ?4, error = ?5, job = ?6, jobs = ?7, count = ?8",
                    params![host, node, model, key, error, job.0, jobs, count],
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
            let roles = &self.routing.alerts.host;
            let body = format!(
                "Dispatch stopped: {node}:{model} on {shown}. {count} {node} jobs in a row \
                 failed there before any model turn, with the same error: {error}\n\n\
                 Tickets at that step wait (`dispatch_stopped`), hold no lane and may be \
                 placed on another host. Other steps and hosts run on. Fix the cause, then \
                 `yard host resume {host} {node}:{model}`.",
                shown = crate::config::shown_host(host)
            );
            let post = self.new_post(&NewPost {
                sender: "yardd".to_string(),
                addressee: Some(roles.first().to_string()),
                kind: PostKind::Alert,
                ticket: None,
                reply_to: None,
                body: body.clone(),
            })?;
            // The roles after the first get the alert as it is.
            for to in roles.rest() {
                self.new_post(&NewPost {
                    sender: "yardd".to_string(),
                    addressee: Some(to.clone()),
                    kind: PostKind::Alert,
                    ticket: None,
                    reply_to: None,
                    body: body.clone(),
                })?;
            }
            self.conn.execute(
                "UPDATE dispatch_stops SET alert = ?2 WHERE id = ?1",
                params![id, post.id],
            )?;
            self.dispatch_stop(host, node, model)
        })
    }

    /// A job of `node` on `model` on `host` succeeded, or failed after a
    /// model turn: the run of instant failures ends.
    pub(crate) fn dispatch_went_on(
        &self,
        host: &str,
        node: &str,
        model: &str,
    ) -> Result<(), StoreError> {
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
    #[cfg(test)]
    pub(crate) fn dispatch_events(&self) -> Result<Vec<(String, Value)>, StoreError> {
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
            // What passes the template's three lines is in the detail.
            .map(|post| format!("{}\n{}", post.body, post.detail.unwrap_or_default()))
            .collect()
    }

    #[test]
    fn an_error_is_its_whole_text_with_ids_and_numbers_stripped() {
        assert_eq!(
            error_key("\n this host refuses harness fiber: job-123 is not started\nmore"),
            "this host refuses harness fiber: job-# is not started more"
        );
        assert_eq!(
            error_key("this host refuses harness fiber: job-9 is not started"),
            error_key("this host refuses harness fiber: job-4410 is not started")
        );
        assert_eq!(
            error_key("session 3f9a1c07-aaaa-4b2e failed"),
            error_key("session 90b2d8e4-bbbb-1c7f failed")
        );
        assert_ne!(
            error_key("this host refuses harness fiber"),
            error_key("this host refuses harness codex")
        );
        // A word with a digit in it is not blanked whole.
        assert_ne!(
            error_key("cannot start fiber2"),
            error_key("cannot start codex3")
        );
        // Nor is everything after the first line, or after the 300th byte.
        assert_ne!(
            error_key("cannot start\nbecause a"),
            error_key("cannot start\nbecause b")
        );
        let long = |tail: &str| format!("{} {tail}", "x".repeat(400));
        assert_ne!(error_key(&long("a")), error_key(&long("b")));
        // Nor after the 16 KiB a key once held.
        let huge = |tail: &str| format!("{} {tail}", "x".repeat(20_000));
        assert_ne!(error_key(&huge("because a")), error_key(&huge("because b")));
        // What a stop shows is still the first line, cut short.
        assert_eq!(error_shown("\n first 12 line\nsecond"), "first # line");
        assert!(error_shown(&long("a")).len() <= ERROR_MAX);
    }

    /// The alert names the host as people see it; its command takes the key.
    #[test]
    fn a_stop_on_a_named_host_keeps_the_key_in_its_command() {
        crate::config::name_for_test("stop-host", "roundhouse-7");
        let (store, _) = store();
        for n in 1..=2 {
            store
                .dispatch_failed("stop-host", "fix", "m", JobId(n), "error a", 2)
                .unwrap();
        }
        let [alert] = alerts(&store).try_into().unwrap();
        assert!(alert.contains("fix:m on roundhouse-7"), "{alert}");
        assert!(
            alert.contains("yard host resume stop-host fix:m"),
            "{alert}"
        );
    }

    /// A job is counted once, however often it is offered again.
    #[test]
    fn a_job_counts_once() {
        let (store, _) = store();
        for _ in 0..9 {
            assert_eq!(
                store
                    .dispatch_failed("box", "fix", "m", JobId(1), "error a", 2)
                    .unwrap(),
                None
            );
        }
        assert!(
            store
                .dispatch_failed("box", "fix", "m", JobId(2), "error a", 2)
                .unwrap()
                .is_some()
        );
    }

    /// Two jobs offered again and again, in turn, are still two jobs.
    #[test]
    fn jobs_offered_in_turn_count_once_each() {
        let (store, _) = store();
        for _ in 0..4 {
            for job in [JobId(1), JobId(2)] {
                assert_eq!(
                    store
                        .dispatch_failed("box", "fix", "m", job, "error a", 3)
                        .unwrap(),
                    None
                );
            }
        }
        assert!(
            store
                .dispatch_failed("box", "fix", "m", JobId(3), "error a", 3)
                .unwrap()
                .is_some()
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
                .dispatch_failed("box", "review", "m-1", JobId(i64::from(n)), &refused(n), 5)
                .unwrap();
            assert_eq!(stop, None, "failure {n}");
        }
        let stop = store
            .dispatch_failed("box", "review", "m-1", JobId(5), &refused(5), 5)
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
                    .dispatch_failed("box", "review", "m-1", JobId(i64::from(n)), &refused(n), 5)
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
                .dispatch_failed(
                    "box",
                    "review",
                    "m-1",
                    JobId(100 + i64::from(n)),
                    &refused(n),
                    5,
                )
                .unwrap();
        }
        assert_eq!(alerts(&store).len(), 2);
    }

    /// A different error, or a job that went on, starts the count again.
    #[test]
    fn a_different_error_or_a_success_resets_the_count() {
        let (store, _) = store();
        let job = std::cell::Cell::new(0);
        let fail = |error: &str| {
            job.set(job.get() + 1);
            store
                .dispatch_failed("box", "fix", "m", JobId(job.get()), error, 5)
                .unwrap()
        };
        for _ in 0..4 {
            fail("error a");
        }
        fail("error b");
        for _ in 0..3 {
            fail("error a");
        }
        store.dispatch_went_on("box", "fix", "m").unwrap();
        for _ in 0..4 {
            assert_eq!(fail("error a"), None);
        }
        assert!(store.dispatch_stops().unwrap().is_empty());
        assert!(alerts(&store).is_empty());
    }

    /// F-3468: a key's list reaches every role it names. A stop's alert goes
    /// to each role `[alerts] host` lists, once.
    #[test]
    fn a_stop_alerts_every_role_the_host_key_lists() {
        let (mut store, _) = store();
        let text = format!(
            "{}\n[roles]\nstandup_chair = \"ops\"\n\n[roles.ops]\n\n[roles.pace]\n\n[alerts]\nhost = [\"ops\", \"pace\"]\n",
            crate::config::testing::full("yard.db")
        );
        let routing = crate::config::testing::parse(&text, std::path::Path::new(""))
            .unwrap()
            .park_routing();
        store.set_routing(routing).unwrap();
        for n in 1..=2 {
            store
                .dispatch_failed("box", "fix", "m", JobId(n), "error a", 2)
                .unwrap();
        }
        let sent = |to: &str| -> Vec<String> {
            store
                .read_posts(&PostFilter {
                    addressee: to,
                    after: 0,
                    kind: None,
                    open_questions: false,
                })
                .unwrap()
                .into_iter()
                .filter(|post| {
                    post.addressee == to && post.sender == "yardd" && post.kind == PostKind::Alert
                })
                .map(|post| post.body)
                .collect()
        };
        let [first] = sent("ops").try_into().unwrap();
        let [copy] = sent("pace").try_into().unwrap();
        assert!(
            first.starts_with("Dispatch stopped: fix:m on box"),
            "{first}"
        );
        assert_eq!(first, copy);
        assert!(alerts(&store).is_empty(), "the default role is not named");
    }
}
