//! Summarise (`docs/design/console-api.md`, ticket 17): the owner's press on
//! a thread queues one model job that summarises it, under a daily token
//! cap. The press is one transaction: it reads the stored summary, finds a
//! job already queued or running for the topic, or takes a reserve from the
//! day's cap and queues one. `yardd`'s engine (`crate::summaries`) starts
//! the job, stops it at its reserve, and ends it here.

use rusqlite::{OptionalExtension, params};

use super::{Store, StoreError};
use crate::types::Timestamp;

/// The most bytes a stored summary holds.
pub(crate) const SUMMARY_MAX_BYTES: usize = 600;

/// What a summary job may spend: `reserve` per job, `per_day` across the
/// jobs of one day in the owner's time zone (`[console] summary_reserve_tokens` and
/// `max_summary_tokens_per_day`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SummaryLimits {
    pub(crate) reserve: u64,
    pub(crate) per_day: u64,
}

/// A topic's summary as the console shows it: the stored row's text, the
/// newest post it covers and when it was written (each `None` with no row);
/// the job queued or running, if any; and why the newest job failed, when it
/// did and no job started after it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SummaryView {
    pub(crate) text: Option<String>,
    pub(crate) upto: Option<i64>,
    pub(crate) at: Option<Timestamp>,
    pub(crate) pending: Option<i64>,
    pub(crate) error: Option<String>,
}

impl SummaryView {}

/// What a press came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Pressed {
    /// The stored summary covers the newest post: nothing started.
    Current(SummaryView),
    /// A job was queued for the press.
    Started(SummaryView),
    /// A job already queued or running for the topic: the press joins it.
    Joined(SummaryView),
    /// The reserve would pass the day's cap: nothing started.
    Capped {
        used: u64,
        per_day: u64,
        day_ends: Timestamp,
    },
}

/// A `summary_jobs` row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SummaryJob {
    pub(crate) id: i64,
    pub(crate) topic: i64,
    pub(crate) upto: i64,
    pub(crate) running: bool,
    pub(crate) reserve: u64,
    pub(crate) key: Option<String>,
    pub(crate) handle: Option<String>,
    pub(crate) at: Timestamp,
    /// The launch error of a job whose launch errored and whose stop is not
    /// yet confirmed: it stays running, holding the topic's fence, until
    /// the stop is (console-api.md, Summarise).
    pub(crate) stopping: Option<String>,
}

impl SummaryJob {
    /// The job runner's key: `t-0-summarise-<at>-<id>`, ticket 0 being no
    /// ticket, as an activation's is.
    pub(crate) fn job_key(&self) -> String {
        format!("t-0-summarise-{}-{}", self.at.0, self.id)
    }
}

/// How a summary job ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SummaryEnd {
    /// It wrote `text`, already cut to [`SUMMARY_MAX_BYTES`].
    Wrote(String),
    /// It failed, for the reason given.
    Failed(String),
}

const JOB_COLUMNS: &str = "id, topic, upto, state, reserve, key, handle, at, stopping";

fn row_job(row: &rusqlite::Row<'_>) -> rusqlite::Result<SummaryJob> {
    let state: String = row.get(3)?;
    let reserve: i64 = row.get(4)?;
    Ok(SummaryJob {
        id: row.get(0)?,
        topic: row.get(1)?,
        upto: row.get(2)?,
        running: state == "running",
        reserve: reserve.max(0) as u64,
        key: row.get(5)?,
        handle: row.get(6)?,
        at: Timestamp(row.get(7)?),
        stopping: row.get(8)?,
    })
}

/// `text` cut to at most `max` bytes at a character boundary, with `…` in
/// place of what was cut.
pub(crate) fn cut(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut end = max.saturating_sub('…'.len_utf8());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", text[..end].trim_end())
}

impl Store {
    /// The newest post of `root`'s topic, an `event` too: what a summary
    /// covers, and the thread reads' `last_id`. The brief leaves events out,
    /// but one makes the stored summary stale all the same.
    fn summary_upto(&self, root: i64) -> Result<i64, StoreError> {
        let topic = self.topic(root)?;
        // A turn message is in no console read, so the summary's `upto` does
        // not wait on one.
        let shown = topic.replies.iter().rev().find(|post| !post.turn);
        Ok(shown.unwrap_or(&topic.root).id)
    }

    /// The tokens summary jobs are charged today: a job queued or
    /// running its reserve, an ended one what it used. A queued job is
    /// charged to the day it is in, as it starts then or later; any other to
    /// the day it started (or, if it never did, ended).
    pub(crate) fn summary_tokens_today(&self) -> Result<u64, StoreError> {
        let day = self.today().start.0;
        let used: i64 = self.conn.query_row(
            "SELECT COALESCE(SUM(CASE WHEN state IN ('queued', 'running') THEN reserve
                                      ELSE COALESCE(tokens, reserve) END), 0)
             FROM summary_jobs
             WHERE state = 'queued' OR COALESCE(started_at, ended_at, at) >= ?1",
            params![day],
            |row| row.get(0),
        )?;
        Ok(used.max(0) as u64)
    }

    /// The summary of the topic `id` is in, as the console shows it.
    pub(crate) fn topic_summary(&self, id: i64) -> Result<SummaryView, StoreError> {
        let root = self.topic(id)?.root.id;
        let stored = self
            .conn
            .query_row(
                "SELECT text, upto, at FROM topic_summaries WHERE topic = ?1",
                params![root],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, i64>(2)?,
                    ))
                },
            )
            .optional()?;
        let newest = self
            .conn
            .query_row(
                "SELECT id, state, error FROM summary_jobs WHERE topic = ?1
                 ORDER BY id DESC LIMIT 1",
                params![root],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, Option<String>>(2)?,
                    ))
                },
            )
            .optional()?;
        let (pending, error) = match newest {
            Some((job, state, _)) if state == "queued" || state == "running" => (Some(job), None),
            Some((_, _, error)) => (None, error),
            None => (None, None),
        };
        Ok(SummaryView {
            text: stored.as_ref().map(|(text, _, _)| text.clone()),
            upto: stored.as_ref().map(|(_, upto, _)| *upto),
            at: stored.as_ref().map(|(_, _, at)| Timestamp(*at)),
            pending,
            error,
        })
    }

    /// The owner pressed Summarise on the topic `id` is in. In one
    /// transaction: a stored summary that covers the newest post is
    /// returned; a job queued or running for the topic is joined; otherwise
    /// a job is queued with `limits.reserve` taken from the day's cap, or,
    /// when the reserve would pass it, nothing starts.
    pub(crate) fn press_summary(
        &self,
        id: i64,
        limits: SummaryLimits,
    ) -> Result<Pressed, StoreError> {
        let tx = self.join()?;
        let root = self.topic(id)?.root.id;
        let view = self.topic_summary(root)?;
        if view.pending.is_some() {
            return Ok(Pressed::Joined(view));
        }
        let upto = self.summary_upto(root)?;
        if view.upto == Some(upto) {
            return Ok(Pressed::Current(view));
        }
        let used = self.summary_tokens_today()?;
        if used.saturating_add(limits.reserve) > limits.per_day {
            return Ok(Pressed::Capped {
                used,
                per_day: limits.per_day,
                day_ends: self.today().next,
            });
        }
        self.conn.execute(
            "INSERT INTO summary_jobs (topic, upto, state, reserve, at)
             VALUES (?1, ?2, 'queued', ?3, ?4)",
            params![
                root,
                upto,
                i64::try_from(limits.reserve).unwrap_or(i64::MAX),
                self.now().0
            ],
        )?;
        let view = self.topic_summary(root)?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(Pressed::Started(view))
    }

    /// Every summary job queued or running, oldest first.
    pub(crate) fn live_summary_jobs(&self) -> Result<Vec<SummaryJob>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {JOB_COLUMNS} FROM summary_jobs WHERE state IN ('queued', 'running')
             ORDER BY id"
        ))?;
        let rows = statement.query_map([], row_job)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Mark a queued summary job running under `key`, before its job starts.
    pub(crate) fn mark_summary_running(&self, id: i64, key: &str) -> Result<(), StoreError> {
        let changed = self.conn.execute(
            "UPDATE summary_jobs SET state = 'running', key = ?2, started_at = ?3
             WHERE id = ?1 AND state = 'queued'",
            params![id, key, self.now().0],
        )?;
        match changed {
            0 => Err(StoreError::Board(format!("summary job {id} is not queued"))),
            _ => Ok(()),
        }
    }

    /// Lower what a queued summary job covers to the newest post its brief
    /// holds in full.
    pub(crate) fn set_summary_upto(&self, id: i64, upto: i64) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE summary_jobs SET upto = ?2 WHERE id = ?1",
            params![id, upto],
        )?;
        Ok(())
    }

    /// Record that a running summary job's launch errored with `why`: it
    /// is to be stopped, and holds its topic's fence until the stop is
    /// confirmed.
    pub(crate) fn set_summary_stopping(&self, id: i64, why: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE summary_jobs SET stopping = ?2 WHERE id = ?1 AND state = 'running'",
            params![id, why],
        )?;
        Ok(())
    }

    pub(crate) fn set_summary_handle(&self, id: i64, handle: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE summary_jobs SET handle = ?2 WHERE id = ?1",
            params![id, handle],
        )?;
        Ok(())
    }

    /// End a queued or running summary job: what it used replaces its
    /// reserve, all of it even when that passes the reserve, and a job that
    /// reported nothing keeps its whole reserve. A job that wrote a summary stores it as the topic's, in the
    /// same transaction; a failed one leaves the stored summary as it was.
    pub(crate) fn end_summary_job(
        &self,
        id: i64,
        end: &SummaryEnd,
        tokens: Option<u64>,
    ) -> Result<(), StoreError> {
        let tx = self.transaction()?;
        let job = self
            .conn
            .query_row(
                &format!(
                    "SELECT {JOB_COLUMNS} FROM summary_jobs
                     WHERE id = ?1 AND state IN ('queued', 'running')"
                ),
                params![id],
                row_job,
            )
            .optional()?
            .ok_or_else(|| StoreError::Board(format!("summary job {id} has already ended")))?;
        let charged = tokens.unwrap_or(job.reserve);
        let now = self.now().0;
        let (state, error) = match end {
            SummaryEnd::Wrote(_) => ("succeeded", None),
            SummaryEnd::Failed(why) => ("failed", Some(why.as_str())),
        };
        self.conn.execute(
            "UPDATE summary_jobs SET state = ?2, tokens = ?3, error = ?4, ended_at = ?5
             WHERE id = ?1",
            params![
                id,
                state,
                i64::try_from(charged).unwrap_or(i64::MAX),
                error,
                now
            ],
        )?;
        if let SummaryEnd::Wrote(text) = end {
            self.conn.execute(
                "INSERT INTO topic_summaries (topic, upto, text, at, job)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT (topic) DO UPDATE SET
                     upto = excluded.upto, text = excluded.text,
                     at = excluded.at, job = excluded.job",
                params![job.topic, job.upto, cut(text, SUMMARY_MAX_BYTES), now, id],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    const DAY_MS: i64 = 24 * 60 * 60 * 1000;
    use crate::ports::clock::fake::FakeClock;
    use crate::store::commitments::parse_at;
    use crate::store::{NewPost, PostKind};

    const LIMITS: SummaryLimits = SummaryLimits {
        reserve: 100,
        per_day: 250,
    };

    fn store() -> Store {
        Store::in_memory(Arc::new(FakeClock::new(Timestamp(1_000_000)))).unwrap()
    }

    fn note(store: &Store) -> i64 {
        let new = NewPost {
            sender: "owner".to_string(),
            addressee: Some("flywheel".to_string()),
            kind: PostKind::Post,
            ticket: None,
            reply_to: None,
            body: "hello".to_string(),
        };
        store.new_post(&new).unwrap().id
    }

    #[test]
    fn a_long_text_is_cut_at_a_character_boundary() {
        let text = "é".repeat(400);
        let cut = cut(&text, SUMMARY_MAX_BYTES);
        assert!(cut.len() <= SUMMARY_MAX_BYTES);
        assert!(cut.ends_with('…'));
        assert_eq!(super::cut("short", 600), "short");
    }

    #[test]
    fn a_press_queues_one_job_and_a_second_joins_it() {
        let store = store();
        let topic = note(&store);
        let Pressed::Started(first) = store.press_summary(topic, LIMITS).unwrap() else {
            panic!("the first press starts a job");
        };
        let job = first.pending.unwrap();
        assert_eq!(first.text, None);
        assert_eq!(
            store.press_summary(topic, LIMITS).unwrap(),
            Pressed::Joined(first)
        );
        assert_eq!(store.live_summary_jobs().unwrap().len(), 1);
        assert_eq!(store.summary_tokens_today().unwrap(), 100);

        store
            .end_summary_job(job, &SummaryEnd::Wrote("Where it stands".into()), Some(30))
            .unwrap();
        let Pressed::Current(view) = store.press_summary(topic, LIMITS).unwrap() else {
            panic!("a current summary starts nothing");
        };
        assert_eq!(view.text.as_deref(), Some("Where it stands"));
        assert_eq!(view.upto, Some(topic));
        assert_eq!(view.pending, None);
        assert_eq!(store.summary_tokens_today().unwrap(), 30);
    }

    #[test]
    fn a_failed_job_keeps_the_old_summary_and_says_why_until_the_next_starts() {
        let store = store();
        let topic = note(&store);
        let Pressed::Started(view) = store.press_summary(topic, LIMITS).unwrap() else {
            panic!("starts");
        };
        store
            .end_summary_job(
                view.pending.unwrap(),
                &SummaryEnd::Wrote("old".into()),
                None,
            )
            .unwrap();
        // No usage reported: charged the whole reserve.
        assert_eq!(store.summary_tokens_today().unwrap(), 100);
        let reply = NewPost {
            sender: "flywheel".to_string(),
            addressee: None,
            kind: PostKind::Post,
            ticket: None,
            reply_to: Some(topic),
            body: "a reply".to_string(),
        };
        store.new_post(&reply).unwrap();
        let Pressed::Started(view) = store.press_summary(topic, LIMITS).unwrap() else {
            panic!("a new post makes it stale");
        };
        store
            .end_summary_job(
                view.pending.unwrap(),
                &SummaryEnd::Failed("it broke".into()),
                Some(500),
            )
            .unwrap();
        let view = store.topic_summary(topic).unwrap();
        assert_eq!(view.text.as_deref(), Some("old"));
        assert_eq!(view.error.as_deref(), Some("it broke"));
        // Charged what it used, though that passed its reserve.
        assert_eq!(store.summary_tokens_today().unwrap(), 600);

        // Over the cap: 600 used, 100 more would pass 250.
        assert!(matches!(
            store.press_summary(topic, LIMITS).unwrap(),
            Pressed::Capped { used: 600, .. }
        ));
        let roomy = SummaryLimits {
            per_day: 1000,
            ..LIMITS
        };
        let Pressed::Started(view) = store.press_summary(topic, roomy).unwrap() else {
            panic!("starts");
        };
        assert_eq!(view.error, None);
        assert_eq!(view.text.as_deref(), Some("old"));
    }

    #[test]
    fn an_event_makes_the_stored_summary_stale() {
        let store = store();
        let topic = note(&store);
        let Pressed::Started(view) = store.press_summary(topic, LIMITS).unwrap() else {
            panic!("starts");
        };
        store
            .end_summary_job(
                view.pending.unwrap(),
                &SummaryEnd::Wrote("s".into()),
                Some(1),
            )
            .unwrap();
        assert!(matches!(
            store.press_summary(topic, LIMITS).unwrap(),
            Pressed::Current(_)
        ));
        // An event in the thread, as a reopen writes.
        let root = store.post(topic).unwrap();
        store
            .topic_event(&root, None, "The owner reopened this thread".to_string())
            .unwrap();
        let replies = store.topic(topic).unwrap().replies;
        let event = replies.last().unwrap();
        assert_eq!(event.kind, PostKind::Event);
        let event = event.id;
        let Pressed::Started(view) = store.press_summary(topic, LIMITS).unwrap() else {
            panic!("an event is a newer post");
        };
        let job = store.live_summary_jobs().unwrap().remove(0);
        assert_eq!((view.pending, job.upto), (Some(job.id), event));
    }

    #[test]
    fn the_cap_counts_one_day_from_midnight_to_midnight_in_the_zone() {
        let at = |text| parse_at(text).unwrap();
        // 11:59 pm PDT on 31 October; 1 November is 25 hours long.
        let clock = Arc::new(FakeClock::new(at("2026-11-01T06:59Z")));
        clock.set_los_angeles();
        let store = Store::in_memory(clock.clone()).unwrap();
        let spend = |tokens| {
            let Pressed::Started(view) = store.press_summary(note(&store), LIMITS).unwrap() else {
                panic!("starts");
            };
            let end = SummaryEnd::Wrote("s".into());
            store
                .end_summary_job(view.pending.unwrap(), &end, Some(tokens))
                .unwrap();
        };
        spend(200);
        assert_eq!(store.summary_tokens_today().unwrap(), 200);
        // Midnight there, in the same UTC day.
        clock.step(at("2026-11-01T07:00Z"));
        assert_eq!(store.summary_tokens_today().unwrap(), 0);
        spend(200);
        // 11:30 pm PST, more than 24 hours after that midnight.
        clock.step(at("2026-11-02T07:30Z"));
        assert_eq!(
            store.press_summary(note(&store), LIMITS).unwrap(),
            Pressed::Capped {
                used: 200,
                per_day: LIMITS.per_day,
                day_ends: at("2026-11-02T08:00Z"),
            }
        );
        clock.step(at("2026-11-02T08:00Z"));
        assert_eq!(store.summary_tokens_today().unwrap(), 0);
    }

    #[test]
    fn a_job_is_charged_to_the_day_it_started_not_the_day_it_was_queued() {
        let clock = Arc::new(FakeClock::new(Timestamp(DAY_MS - 1_000)));
        let store = Store::in_memory(clock.clone()).unwrap();
        let topic = note(&store);
        let Pressed::Started(view) = store.press_summary(topic, LIMITS).unwrap() else {
            panic!("starts");
        };
        let job = view.pending.unwrap();
        // Queued just before midnight, it starts after: it counts on day two.
        clock.step(Timestamp(DAY_MS + 5_000));
        assert_eq!(store.summary_tokens_today().unwrap(), 100);
        store.mark_summary_running(job, "k").unwrap();
        assert_eq!(store.summary_tokens_today().unwrap(), 100);
        store
            .end_summary_job(job, &SummaryEnd::Failed("x".into()), Some(40))
            .unwrap();
        assert_eq!(store.summary_tokens_today().unwrap(), 40);
        // Day three: it started on day two.
        clock.step(Timestamp(2 * DAY_MS + 5_000));
        assert_eq!(store.summary_tokens_today().unwrap(), 0);
    }
}
