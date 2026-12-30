//! Quota readings (`docs/design/models.md`, section 2): one per provider.
//! A job that fails on a provider's limit writes `depleted` until the
//! limit's reset; a pick reads them all.

use rusqlite::{OptionalExtension, params};

use super::{Store, StoreError};
use crate::values::ids::Timestamp;
use crate::values::runner::QuotaView;

/// One provider's reading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuotaReading {
    pub provider: String,
    /// `healthy`, `warning`, `critical`, `depleted` or `unknown`.
    pub status: String,
    /// Percent left on the tightest limit, when known.
    pub left: Option<i64>,
    /// When that limit resets, when known.
    pub resets_at: Option<Timestamp>,
    pub at: Timestamp,
    /// `feed` or `job`.
    pub source: String,
    /// The feed's name for the provider, on a quota's reading.
    pub service: Option<String>,
    /// The feed's label for the quota, on a quota's reading.
    pub label: Option<String>,
    /// How long the quota's period is, when the feed gives it.
    pub period_minutes: Option<i64>,
    /// The feed's percent left in hundredths, fraction kept, for the pace.
    /// `None` where only `left` is known.
    pub left_hundredths: Option<i64>,
}

impl QuotaReading {
    /// Whether the reading keeps its provider out at `now`: `depleted`
    /// with a reset still to come. A `depleted` reading with no reset holds
    /// until another reading replaces it.
    pub(crate) fn out_at(&self, now: Timestamp) -> bool {
        self.status == "depleted" && self.resets_at.is_none_or(|reset| reset > now)
    }

    /// Why the provider is out, as a pick and an alert name it.
    pub(crate) fn why(&self) -> String {
        match self.resets_at {
            Some(reset) => format!(
                "{} depleted until {}",
                self.provider,
                super::shown_at(reset)
            ),
            None => format!("{} depleted", self.provider),
        }
    }
}

impl Store {
    /// `provider` refused a job on its limit: it is `depleted` until
    /// `until`, read from the job.
    pub fn quota_depleted(&self, provider: &str, until: Timestamp) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO quota_readings (provider, status, left_pct, resets_at, at, source)
             VALUES (?1, 'depleted', 0, ?2, ?3, 'job')
             ON CONFLICT (provider, source) DO UPDATE SET
                status = 'depleted', left_pct = 0, resets_at = ?2, at = ?3",
            params![provider, until.0, self.now().0],
        )?;
        Ok(())
    }

    /// Store `reading` as its provider's, replacing what was there.
    pub fn set_quota_reading(&self, reading: &QuotaReading) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT OR REPLACE INTO quota_readings
                (provider, status, left_pct, resets_at, at, source, service, label,
                 period_minutes, left_hundredths)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                reading.provider,
                reading.status,
                reading.left,
                reading.resets_at.map(|at| at.0),
                reading.at.0,
                reading.source,
                reading.service,
                reading.label,
                reading.period_minutes,
                reading.left_hundredths,
            ],
        )?;
        Ok(())
    }

    /// Every stored reading, by provider.
    pub fn quota_readings(&self) -> Result<Vec<QuotaReading>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT provider, status, left_pct, resets_at, at, source, service, label,
                    period_minutes, left_hundredths
             FROM quota_readings ORDER BY provider",
        )?;
        let rows = statement
            .query_map([], |row| {
                Ok(QuotaReading {
                    provider: row.get(0)?,
                    status: row.get(1)?,
                    left: row.get(2)?,
                    resets_at: row.get::<_, Option<i64>>(3)?.map(Timestamp),
                    at: Timestamp(row.get(4)?),
                    source: row.get(5)?,
                    service: row.get(6)?,
                    label: row.get(7)?,
                    period_minutes: row.get(8)?,
                    left_hundredths: row.get(9)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(rows)
    }

    /// Set the `[quota]` keys a condition's detail reads readings with.
    pub(crate) fn with_quota(mut self, quota: crate::values::quota::Quota) -> Store {
        self.quota = quota;
        self
    }

    /// Replace the feed's readings with `readings`, one successful read of
    /// the feed: a provider it no longer lists has no reading, so is
    /// `unknown`. A `job` reading of `depleted` is a row of its own, so it
    /// outlasts the feed's until its reset, and the feed's last reading
    /// stands again after it.
    pub fn set_feed_readings(&self, readings: &[QuotaReading]) -> Result<(), StoreError> {
        self.set_feed_readings_sparing(readings, &[])
    }

    /// As [`Store::set_feed_readings`], but the feed rows of the providers
    /// `spared` names stand: their `<id>` and `<id>#<key>` rows, from the
    /// last read that could read them (models.md, section 2).
    pub(crate) fn set_feed_readings_sparing(
        &self,
        readings: &[QuotaReading],
        spared: &[String],
    ) -> Result<(), StoreError> {
        let tx = self.transaction()?;
        let stored: Vec<String> = {
            let mut query =
                tx.prepare("SELECT provider FROM quota_readings WHERE source = 'feed'")?;
            let rows = query.query_map([], |row| row.get(0))?;
            rows.collect::<Result<_, _>>()?
        };
        for provider in stored {
            let is_spared = spared.iter().any(|id| {
                provider == *id
                    || provider
                        .strip_prefix(id.as_str())
                        .is_some_and(|rest| rest.starts_with('#'))
            });
            if !is_spared {
                tx.execute(
                    "DELETE FROM quota_readings WHERE provider = ?1 AND source = 'feed'",
                    [provider],
                )?;
            }
        }
        for reading in readings {
            tx.execute(
                "INSERT INTO quota_readings
                    (provider, status, left_pct, resets_at, at, source, service, label,
                     period_minutes, left_hundredths)
                 VALUES (?1, ?2, ?3, ?4, ?5, 'feed', ?6, ?7, ?8, ?9)",
                params![
                    reading.provider,
                    reading.status,
                    reading.left,
                    reading.resets_at.map(|at| at.0),
                    reading.at.0,
                    reading.service,
                    reading.label,
                    reading.period_minutes,
                    reading.left_hundredths,
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// When the feed says `provider`'s limit resets, for a job that hit it
    /// and whose message gave no reset: the reset of the entry's
    /// `quota_key` when the feed lists it, else of the provider's tightest
    /// limit. `None` with no fresh feed reading, or one whose reset is
    /// past.
    pub(crate) fn feed_reset(
        &self,
        provider: &str,
        quota_key: Option<&str>,
        quota: &crate::values::quota::Quota,
    ) -> Result<Option<Timestamp>, StoreError> {
        let now = self.now();
        let readings = self.quota_readings()?;
        let fresh = |key: &str| {
            readings.iter().find(|reading| {
                reading.provider == key && reading.source == "feed" && !stale(reading, now, quota)
            })
        };
        let keyed = quota_key.and_then(|key| fresh(&QuotaView::key(provider, Some(key))));
        Ok(keyed
            .or_else(|| fresh(provider))
            .and_then(|reading| reading.resets_at)
            .filter(|reset| *reset > now))
    }

    /// Whether any ticket is open: the feed is read only then.
    pub(crate) fn any_ticket_open(&self) -> Result<bool, StoreError> {
        let open = super::text(&super::TicketState::Open)?;
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM tickets WHERE state = ?1)",
            [open],
            |row| row.get(0),
        )?)
    }

    /// What the readings say now, as a pick reads them
    /// (`docs/design/models.md`, sections 2 and 3): the providers a job
    /// refused, the readings that keep an entry out (`depleted`, or under
    /// the provider's `min_left`), those `critical`, and those known to
    /// have room, with the paces of their limits. A feed reading older than
    /// `max_age_minutes` is `unknown`, as is any status but the four.
    pub(crate) fn quota_view(
        &self,
        quota: &crate::values::quota::Quota,
    ) -> Result<QuotaView, StoreError> {
        let now = self.now();
        let mut view = QuotaView::default();
        for reading in self.quota_readings()? {
            let key = reading.provider.clone();
            if reading.source == "job" {
                if reading.out_at(now) {
                    view.held.insert(key, reading.why());
                }
                continue;
            }
            if stale(&reading, now, quota) {
                continue;
            }
            match reading.status.as_str() {
                "depleted" => {
                    view.out.insert(key.clone(), reading.why());
                }
                "critical" => {
                    let why = format!("{key} critical: kept for tickets in flight");
                    view.critical.insert(key.clone(), why);
                    view.known.insert(key.clone());
                }
                "healthy" | "warning" => {
                    view.known.insert(key.clone());
                }
                // Any other status reads as `unknown`: not known to have
                // room, but its percent left still meets the floor.
                _ => {}
            }
            let provider = key.split(QuotaView::KEY_SEP).next().unwrap_or_default();
            // A quota's own pace, and its provider's: the lowest of its
            // quotas'.
            if provider != key
                && let Some(pace) = super::pace::pace(&reading, now)
            {
                view.paces.insert(key.clone(), pace);
                let lowest = view.paces.entry(provider.to_string()).or_insert(pace);
                *lowest = pace.min(*lowest);
            }
            let floor = quota.providers.get(provider).and_then(|p| p.min_left);
            if let (Some(left), Some(floor)) = (reading.left, floor)
                && left < floor
            {
                let why = format!("{key} has {left}% left, under min_left {floor}");
                view.out.entry(key).or_insert(why);
            }
        }
        Ok(view)
    }
}

/// Whether a feed reading is older than `[quota] max_age_minutes`.
fn stale(reading: &QuotaReading, now: Timestamp, quota: &crate::values::quota::Quota) -> bool {
    let max_age = i64::from(quota.max_age_minutes) * 60_000;
    now.0.saturating_sub(reading.at.0) > max_age
}

/// One provider's line of the model measures on `GET /api/system`
/// (`docs/design/models.md`, section 5) over a window.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct ProviderMeasure {
    pub(crate) provider: String,
    /// Jobs started on the provider: one per job, by its latest
    /// `job.model_picked`.
    pub(crate) started: u32,
    /// Of those, the fallbacks ([`is_fallback`]).
    pub(crate) fallbacks: u32,
    /// Tokens those jobs used, input plus output, as their rows record.
    pub(crate) tokens: i64,
    /// Jobs on the provider that failed on its limit: a `job.retried` with
    /// rule `quota`.
    pub(crate) limit_failures: u32,
}

/// `model_moves` of the model measures (section 5, D-184-1): `yard unpark
/// --model` moves over a window and what came of them.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct ModelMoves {
    /// `unparked` records in the window that carry a `model`.
    pub(crate) moves: u32,
    /// The tickets they moved.
    pub(crate) tickets: u32,
    /// Of those tickets, how many merged after their last move in the
    /// window with no `parked` between.
    pub(crate) merged_clean: u32,
}

/// Whether the `job.model_picked` of `payload` is a fallback: it passed an
/// entry over for any reason but its pace. An entry in both `skipped` and
/// `paces` could have run (models.md, section 3).
pub(super) fn is_fallback(payload: &serde_json::Value) -> bool {
    let rows = |key: &str| payload[key].as_array().map_or(&[][..], Vec::as_slice);
    rows("skipped").iter().any(|entry| {
        !rows("paces")
            .iter()
            .any(|pace| pace["model"] == entry["model"])
    })
}

impl Store {
    /// Per provider, the picks, fallbacks, tokens and limit failures of the
    /// jobs started since `since`, by provider name.
    pub(crate) fn provider_measures(
        &self,
        since: Timestamp,
    ) -> Result<Vec<ProviderMeasure>, StoreError> {
        use std::collections::BTreeMap;
        let mut statement = self.conn.prepare(
            "SELECT events.payload, jobs.tokens FROM events
             LEFT JOIN jobs ON jobs.id = json_extract(events.payload, '$.job')
             WHERE events.name = 'job.model_picked' AND events.at >= ?1
             ORDER BY events.seq",
        )?;
        let payloads: Vec<(String, Option<i64>)> = statement
            .query_map([since.0], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?;
        // The latest pick of each job is the one it started on.
        let mut picks: BTreeMap<i64, (String, bool, Option<i64>)> = BTreeMap::new();
        for (payload, tokens) in payloads {
            let payload: serde_json::Value = serde_json::from_str(&payload)?;
            let (Some(job), Some(provider)) =
                (payload["job"].as_i64(), payload["provider"].as_str())
            else {
                continue;
            };
            picks.insert(job, (provider.to_string(), is_fallback(&payload), tokens));
        }
        let mut by_provider: BTreeMap<String, ProviderMeasure> = BTreeMap::new();
        for (_, (provider, fallback, used)) in picks {
            let line = by_provider
                .entry(provider.clone())
                .or_insert_with(|| ProviderMeasure {
                    provider,
                    ..ProviderMeasure::default()
                });
            line.started += 1;
            line.fallbacks += u32::from(fallback);
            line.tokens += used.unwrap_or(0);
        }
        // A limit failure counts against the provider its job's row records.
        let mut statement = self.conn.prepare(
            "SELECT jobs.provider FROM events
             JOIN jobs ON jobs.id = json_extract(events.payload, '$.job')
             WHERE events.name = 'job.retried' AND events.at >= ?1
               AND json_extract(events.payload, '$.rule') = 'quota'
               AND jobs.provider IS NOT NULL",
        )?;
        let failed: Vec<String> = statement
            .query_map([since.0], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        for provider in failed {
            by_provider
                .entry(provider.clone())
                .or_insert_with(|| ProviderMeasure {
                    provider,
                    ..ProviderMeasure::default()
                })
                .limit_failures += 1;
        }
        Ok(by_provider.into_values().collect())
    }

    /// Whole minutes each `quota:<step>` condition was open within the
    /// window from `since` to now, by step, longest first: a span opened
    /// before the window counts from its start, and one still open to now.
    /// Nothing counts before `condition_spans` was added or last pruned,
    /// as in [`Store::wait_report`].
    pub(crate) fn quota_waited_minutes(
        &self,
        since: Timestamp,
    ) -> Result<Vec<(String, i64)>, StoreError> {
        let added: i64 = self.conn.query_row(
            "SELECT applied_at FROM migrations WHERE name = ?1",
            [super::conditions::SPANS_MIGRATION],
            |row| row.get(0),
        )?;
        let cut: i64 = self
            .conn
            .query_row("SELECT cut_at FROM condition_spans_cut", [], |row| {
                row.get(0)
            })
            .optional()?
            .unwrap_or(0);
        let from = since.0.max(added).max(cut);
        let now = self.now().0;
        let mut statement = self.conn.prepare(
            "SELECT condition, opened_at, closed_at FROM condition_spans
             WHERE condition LIKE 'quota:%' AND (closed_at IS NULL OR closed_at > ?1)",
        )?;
        let rows: Vec<(String, i64, Option<i64>)> = statement
            .query_map([from], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
            .collect::<Result<_, _>>()?;
        let mut by_step: std::collections::BTreeMap<String, i64> = Default::default();
        for (condition, opened, closed) in rows {
            let ms = (closed.unwrap_or(now).min(now) - opened.max(from)).max(0);
            let step = condition.trim_start_matches("quota:").to_string();
            *by_step.entry(step).or_default() += ms;
        }
        let mut waits: Vec<(String, i64)> = by_step
            .into_iter()
            .map(|(step, ms)| (step, ms / 60_000))
            .collect();
        waits.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        Ok(waits)
    }

    /// `model_moves` since `since`: each `unparked` that carries a `model`,
    /// and of the tickets moved, those that merged after their last move
    /// with no further park: `yard unpark --model` writes the `model`.
    pub(crate) fn model_moves(&self, since: Timestamp) -> Result<ModelMoves, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT ticket_id, seq FROM events WHERE name = ?1 AND at >= ?2
               AND json_type(payload, '$.model') = 'text'
             ORDER BY seq",
        )?;
        let rows: Vec<(i64, i64)> = statement
            .query_map(
                params![crate::values::constants::UNPARKED, since.0],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?
            .collect::<Result<_, _>>()?;
        let mut last: std::collections::BTreeMap<i64, i64> = std::collections::BTreeMap::new();
        for (ticket, seq) in &rows {
            last.insert(*ticket, *seq);
        }
        let mut merged_clean = 0;
        for (ticket, seq) in &last {
            let mut clean = false;
            for event in self.events(crate::values::ids::TicketId(*ticket))? {
                if event.seq <= *seq {
                    continue;
                }
                match event.name.as_str() {
                    "parked" => break,
                    "merge.done" => {
                        clean = true;
                        break;
                    }
                    _ => {}
                }
            }
            merged_clean += u32::from(clean);
        }
        Ok(ModelMoves {
            moves: rows.len() as u32,
            tickets: last.len() as u32,
            merged_clean,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::values::clock::fake::FakeClock;

    /// A provider marked out by a job is out until its reset, then back,
    /// and the reading outlives the connection that wrote it.
    #[test]
    fn a_depleted_reading_holds_until_its_reset_and_survives_a_restart() {
        let dir = crate::store::testing::temp_path("quota");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("yard.db");
        let clock = Arc::new(FakeClock::new(Timestamp(1_000)));
        {
            let store = Store::open(&path, clock.clone()).unwrap();
            store.quota_depleted("p1", Timestamp(61_000)).unwrap();
        }
        let store = Store::open(&path, clock.clone()).unwrap();
        let view = store.quota_view(&Default::default()).unwrap();
        let until = crate::store::shown_at(Timestamp(61_000));
        assert_eq!(
            view.held.get("p1"),
            Some(&format!("p1 depleted until {until}"))
        );
        let reading = &store.quota_readings().unwrap()[0];
        assert_eq!(
            (reading.status.as_str(), reading.source.as_str()),
            ("depleted", "job")
        );
        clock.step(Timestamp(61_000));
        assert!(
            store
                .quota_view(&Default::default())
                .unwrap()
                .held
                .is_empty()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn provider_measures_use_a_fixed_number_of_statements() {
        use crate::store::testing::{store, ticket};
        use crate::values::runner::JobKind;
        use serde_json::json;
        use std::ffi::{c_int, c_uint, c_void};
        use std::sync::atomic::{AtomicUsize, Ordering};

        // SQLITE_TRACE_STMT fires on every execution, including reuse of a
        // prepared statement; the operation counter only counts preparations.
        unsafe extern "C" fn statement(
            _: c_uint,
            context: *mut c_void,
            _: *mut c_void,
            _: *mut c_void,
        ) -> c_int {
            unsafe { &*context.cast::<AtomicUsize>() }.fetch_add(1, Ordering::Relaxed);
            0
        }
        let measure = |store: &Store| {
            let executions = AtomicUsize::new(0);
            let db = unsafe { store.conn.handle() };
            unsafe {
                assert_eq!(
                    rusqlite::ffi::sqlite3_trace_v2(
                        db,
                        rusqlite::ffi::SQLITE_TRACE_STMT,
                        Some(statement),
                        (&executions as *const AtomicUsize).cast_mut().cast(),
                    ),
                    rusqlite::ffi::SQLITE_OK
                );
            }
            let result = store.provider_measures(Timestamp(0));
            unsafe {
                rusqlite::ffi::sqlite3_trace_v2(db, 0, None, std::ptr::null_mut());
            }
            (result.unwrap(), executions.load(Ordering::Relaxed))
        };

        let (store, _) = store();
        let id = ticket(&store, "picks", &[]).id;
        let run = store.start_run(id, "host").unwrap();
        let seed = |store: &Store, n| {
            for _ in 0..n {
                let job = store.new_job(run, id, JobKind::Build).unwrap().id;
                store
                    .append_event(
                        id,
                        "job.model_picked",
                        &json!({"job": job, "provider": "p"}),
                    )
                    .unwrap();
            }
        };
        seed(&store, 10);
        let (small_result, small) = measure(&store);
        assert_eq!(small_result[0].started, 10);
        seed(&store, 90);
        let (big_result, big) = measure(&store);
        assert_eq!(big_result[0].started, 100);
        assert_eq!(small, big, "10 picks: {small}, 100 picks: {big}");
    }

    /// Section 5's measures from a store with known picks, fallbacks,
    /// tokens and limit failures: one line per provider, a pick before the
    /// window left out, and a job picked twice counted once, on its latest.
    #[test]
    fn known_picks_fallbacks_and_limit_failures_give_the_expected_figures() {
        use crate::store::testing::{store, ticket};
        use crate::values::ids::Tier;
        use crate::values::runner::{JobKind, JobModel, JobState};
        use serde_json::json;

        let (store, clock) = store();
        let id = ticket(&store, "t", &[]).id;
        let run = store.start_run(id, "host").unwrap();
        let entry = |model: &str, provider: &str| JobModel {
            model: model.to_string(),
            family: "f".to_string(),
            provider: provider.to_string(),
            harness: None,
        };
        // `(model, provider, skipped, tokens)` for each job started.
        let started = |kind, model: &str, provider: &str, skipped: bool, tokens: Option<u64>| {
            let job = store.new_job(run, id, kind).unwrap().id;
            store
                .set_job_model(job, &entry(model, provider), Tier::Normal)
                .unwrap();
            let skipped = match skipped {
                true => json!([{"model": "a", "why": "p1 depleted"}]),
                false => json!([]),
            };
            store
                .append_event(
                    id,
                    "job.model_picked",
                    &json!({"job": job, "model": model, "provider": provider, "skipped": skipped}),
                )
                .unwrap();
            store
                .finish_job(job, JobState::Succeeded, "log", tokens)
                .unwrap();
            job
        };
        // Before the window: not counted.
        started(JobKind::Build, "a", "p1", false, Some(999));
        clock.step(Timestamp(10 * 86_400_000));
        let since = Timestamp(3 * 86_400_000);
        // p1: two first picks, one of which failed on its limit.
        let failed = started(JobKind::Build, "a", "p1", false, Some(100));
        store
            .append_event(
                id,
                "job.retried",
                &json!({"job": failed, "kind": "build", "rule": "quota"}),
            )
            .unwrap();
        // The second passed an equal over on its pace: no fallback.
        let paced = started(JobKind::Review, "a", "p1", true, None);
        store
            .append_event(
                id,
                "job.model_picked",
                &json!({"job": paced, "model": "a", "provider": "p1",
                        "skipped": [{"model": "z", "why": "its pace is 0.93"}],
                        "paces": [{"model": "z", "pace_pct": 93}, {"model": "a", "pace_pct": 110}]}),
            )
            .unwrap();
        // A retry on another rule is no limit failure.
        store
            .append_event(
                id,
                "job.retried",
                &json!({"job": failed, "kind": "build", "rule": "no_result"}),
            )
            .unwrap();
        // p2: the build retried after the limit, a fallback, and a fix that
        // was picked twice, first as a fallback, then on the first entry.
        started(JobKind::Build, "b", "p2", true, Some(40));
        let fix = started(JobKind::Fix, "b", "p2", true, Some(7));
        store
            .append_event(
                id,
                "job.model_picked",
                &json!({"job": fix, "model": "b", "provider": "p2", "skipped": []}),
            )
            .unwrap();

        let measures = store.provider_measures(since).unwrap();
        assert_eq!(
            measures,
            vec![
                ProviderMeasure {
                    provider: "p1".to_string(),
                    started: 2,
                    fallbacks: 0,
                    tokens: 100,
                    limit_failures: 1,
                },
                ProviderMeasure {
                    provider: "p2".to_string(),
                    started: 2,
                    fallbacks: 1,
                    tokens: 47,
                    limit_failures: 0,
                },
            ]
        );
        // No unpark carries a model before M5: no move (D-184-1).
        store
            .append_event(
                id,
                crate::values::constants::UNPARKED,
                &json!({"by": "flywheel"}),
            )
            .unwrap();
        assert_eq!(store.model_moves(since).unwrap(), ModelMoves::default());
    }

    /// `model_moves`: every unpark with a model is a move; a ticket counts
    /// as merged clean when its merge follows its last move with no park
    /// between.
    #[test]
    fn a_model_move_counts_merged_clean_only_with_no_park_after_it() {
        use crate::store::testing::{store, ticket};
        use serde_json::json;

        let (store, _) = store();
        let unpark = json!({"by": "flywheel", "model": "big"});
        let clean = ticket(&store, "clean", &[]).id;
        let reparked = ticket(&store, "reparked", &[]).id;
        let open = ticket(&store, "open", &[]).id;
        for (id, names) in [
            (
                clean,
                vec!["parked", "unparked", "parked", "unparked", "merge.done"],
            ),
            (reparked, vec!["parked", "unparked", "parked", "merge.done"]),
            (open, vec!["parked", "unparked"]),
        ] {
            for name in names {
                let payload = match name {
                    "unparked" => unpark.clone(),
                    _ => json!({"reason": "job_failed"}),
                };
                store.append_event(id, name, &payload).unwrap();
            }
        }
        assert_eq!(
            store.model_moves(Timestamp(0)).unwrap(),
            ModelMoves {
                moves: 4,
                tickets: 3,
                merged_clean: 1,
            }
        );
    }

    /// A quota wait open before the window counts from its start, a span
    /// closed before it counts nothing, and one still open counts to now.
    #[test]
    fn waited_minutes_count_the_part_of_each_span_inside_the_window() {
        use crate::store::testing::{store, ticket};

        let (store, clock) = store();
        let id = ticket(&store, "t", &[]).id;
        let day = 24 * 60 * 60 * 1000;
        clock.step(Timestamp(20 * day));
        // Closed before the window: nothing.
        store.condition_hold("quota:fix", id).unwrap();
        clock.step(Timestamp(21 * day));
        store.condition_close("quota:fix").unwrap();
        // Opened 3 days before the window, still open at its end.
        clock.step(Timestamp(22 * day));
        store.condition_hold("quota:build", id).unwrap();
        clock.step(Timestamp(33 * day));
        let since = Timestamp(30 * day);
        assert_eq!(
            store.quota_waited_minutes(since).unwrap(),
            vec![("build".to_string(), 3 * 24 * 60)]
        );
    }

    /// A jobs row whose tokens cannot be read as a number (the statement
    /// prepares; the row read fails) is the store's error, not zero.
    #[test]
    fn an_unreadable_tokens_column_is_an_error_not_zero_tokens() {
        use crate::store::testing::{store, ticket};
        use crate::values::runner::JobKind;
        use serde_json::json;

        let (store, _) = store();
        let id = ticket(&store, "t", &[]).id;
        let run = store.start_run(id, "host").unwrap();
        let job = store.new_job(run, id, JobKind::Build).unwrap().id;
        store
            .append_event(
                id,
                "job.model_picked",
                &json!({"job": job, "model": "a", "provider": "p1", "skipped": []}),
            )
            .unwrap();
        store
            .conn
            .execute_batch(
                "PRAGMA foreign_keys = OFF;
                 PRAGMA legacy_alter_table = ON;
                 ALTER TABLE jobs RENAME TO jobs_kept;
                 CREATE VIEW jobs AS SELECT id, provider, 'many' AS tokens FROM jobs_kept;",
            )
            .unwrap();
        assert!(store.provider_measures(Timestamp(0)).is_err());
    }
}
