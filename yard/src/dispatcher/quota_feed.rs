//! The quota feed (`docs/design/models.md`, section 2, "A feed"): read in
//! the background every `[quota] refresh_secs` while a ticket is open. A
//! tick starts a read and takes the one that finished; it never waits on
//! one, so no job start waits on the feed.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Duration;

use serde::Deserialize;
use serde_json::Value;

use crate::config::Quota;
use crate::ports::job_runner::QuotaView;
use crate::service::work_log::WorkLog;
use crate::store::pace::MAX_PERIOD_MINUTES;
use crate::store::{QuotaReading, Store};
use crate::types::Timestamp;

/// Reads the feed at a URL: its body, or why it could not.
pub(crate) type Fetch = Arc<dyn Fn(&str) -> Result<String, String> + Send + Sync>;

/// The feed's reader, kept by the dispatcher across ticks.
pub(crate) struct Reader {
    fetch: Fetch,
    /// The read in flight, when one is.
    pending: Option<Receiver<Result<String, String>>>,
    /// When the last read started, on the clock's monotonic reading.
    last_start: Option<Duration>,
    /// The providers the last read could not read, each with its reason,
    /// so a reason is logged once per change and not on every read.
    unreadable: BTreeMap<String, String>,
    /// Where its reads' CPU is counted.
    work: Arc<WorkLog>,
}

impl Reader {
    pub(crate) fn new(fetch: Fetch) -> Reader {
        Reader {
            fetch,
            pending: None,
            last_start: None,
            unreadable: BTreeMap::new(),
            work: Arc::default(),
        }
    }

    /// Count the CPU of its reads in `work`.
    pub(crate) fn noting(self, work: Arc<WorkLog>) -> Reader {
        Reader { work, ..self }
    }

    /// A reader that fetches over HTTP.
    pub(crate) fn live() -> Reader {
        Reader::new(Arc::new(get))
    }

    /// One tick's turn: store a read that finished, and start one when
    /// none is in flight, a feed is set, `refresh_secs` have passed since
    /// the last began and a ticket is open. A read that fails leaves the
    /// last readings, which age out.
    pub(crate) fn turn(&mut self, store: &Store, quota: &Quota, now: Duration) {
        if let Some(pending) = &self.pending {
            let body = match pending.try_recv() {
                Ok(body) => body,
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => Err("the read ended".to_string()),
            };
            self.pending = None;
            // Each read also records the subscriptions' readings for Fuel
            // (console-api.md, System), at most every 15 minutes each.
            let stored = body.and_then(|body| parse(&body)).and_then(|parsed| {
                self.note_unreadable(&parsed.unreadable);
                let spared: Vec<String> =
                    parsed.unreadable.iter().map(|(id, _)| id.clone()).collect();
                store
                    .set_feed_readings_sparing(&parsed.readings, &spared)
                    .and_then(|()| store.record_quota_history(&parsed.readings))
                    .map_err(|e| e.to_string())
            });
            if let Err(error) = stored {
                eprintln!("yardd: reading the quota feed: {error}");
            }
        }
        let Some(url) = quota.feed.clone() else {
            return;
        };
        let every = Duration::from_secs(quota.refresh_secs);
        if self
            .last_start
            .is_some_and(|last| now.saturating_sub(last) < every)
        {
            return;
        }
        match store.any_ticket_open() {
            Ok(true) => {}
            Ok(false) => return,
            Err(error) => {
                eprintln!("yardd: reading the quota feed: {error}");
                return;
            }
        }
        self.last_start = Some(now);
        let (send, receive) = mpsc::channel();
        let fetch = self.fetch.clone();
        let work = self.work.clone();
        crate::service::named_thread("quota-feed", move || {
            let _cpu = work.cpu_span("quota feed read");
            let _ = send.send(fetch(&url));
        });
        self.pending = Some(receive);
    }
}

impl Reader {
    /// Logs each provider the read could not read, once for each change of
    /// its reason, and forgets those a read now reads.
    fn note_unreadable(&mut self, unreadable: &[(String, String)]) {
        for (id, reason) in unreadable {
            if self.unreadable.get(id) != Some(reason) {
                eprintln!(
                    "yardd: quota feed: {id} is unreadable, its last readings stand: {reason}"
                );
                self.unreadable.insert(id.clone(), reason.clone());
            }
        }
        self.unreadable
            .retain(|id, _| unreadable.iter().any(|(other, _)| other == id));
    }
}

/// `GET url`, given 30 seconds.
fn get(url: &str) -> Result<String, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(30)))
        .user_agent("yard")
        .build()
        .into();
    let mut response = agent.get(url).call().map_err(|e| e.to_string())?;
    if !response.status().is_success() {
        return Err(format!("{url} answered {}", response.status()));
    }
    response
        .body_mut()
        .read_to_string()
        .map_err(|e| e.to_string())
}

/// The feed's top level (D-183-1, as amended by t-1380): `generatedAt`,
/// `providers` and `disabledProviderIds` are required, and each provider
/// entry is one value read on its own. Fields not named are ignored.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Feed {
    generated_at: String,
    providers: Vec<Value>,
    disabled_provider_ids: Vec<String>,
}

/// What a feed body gives: the readings of every entry that could be read,
/// and the entries that could not, each with its id and why (models.md,
/// section 2). An unreadable provider's last stored readings stand.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Parsed {
    pub(crate) readings: Vec<QuotaReading>,
    pub(crate) unreadable: Vec<(String, String)>,
}

/// The readings a feed body gives (D-183-1): per provider one reading under
/// its `id`, with its status, the lowest percent left and that limit's
/// reset, and one under `<id>#<key>` for each of its quotas. The tightest
/// limit is chosen on the percent as the feed gives it; a reading's `left`
/// keeps its whole part, so a floor read against it is never passed by
/// rounding up, and `left_hundredths` keeps the fraction for the pace. A disabled provider gives none and is not read. A provider entry
/// that cannot be read is reported in `unreadable` (t-1380), and the other
/// providers are still read. A body not of the feed's shape is an error.
pub(crate) fn parse(body: &str) -> Result<Parsed, String> {
    let feed: Feed =
        serde_json::from_str(body).map_err(|e| format!("not the feed's shape: {e}"))?;
    rfc3339(&feed.generated_at)
        .ok_or_else(|| format!("generatedAt {:?} is not a time", feed.generated_at))?;
    let mut parsed = Parsed::default();
    for entry in &feed.providers {
        let id = entry
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| "a provider entry has no id".to_string())?;
        if feed.disabled_provider_ids.iter().any(|off| off == id) {
            continue;
        }
        match provider_readings(entry, id) {
            Ok(mut readings) => parsed.readings.append(&mut readings),
            Err(reason) => parsed.unreadable.push((id.to_string(), reason)),
        }
    }
    Ok(parsed)
}

/// One provider entry's readings, its quotas' first. Its `status`,
/// `capturedAt` and `quotas` are required, and each quota's `key` and
/// `status`. A quota's `percentRemaining` and `resetsAt` may be absent:
/// without a percent the quota is left out of the lowest; without a reset
/// it has none. Its `periodMinutes` is optional: one that is not a whole
/// number of minutes up to a year is as if absent. Either present but bad, a null included, makes the entry
/// unreadable.
fn provider_readings(entry: &Value, id: &str) -> Result<Vec<QuotaReading>, String> {
    let status = text(entry, "status")?;
    let at = rfc3339(text(entry, "capturedAt")?)
        .ok_or_else(|| "capturedAt is not a time".to_string())?;
    let quotas = entry
        .get("quotas")
        .and_then(Value::as_array)
        .ok_or_else(|| "quotas is missing or not a list".to_string())?;
    let mut readings = Vec::new();
    let mut lowest: Option<(f64, Option<Timestamp>)> = None;
    let service = reader_name(entry, "name");
    for quota in quotas {
        let key = text(quota, "key")?;
        let quota_status = text(quota, "status")?;
        let left = match quota.get("percentRemaining") {
            None => None,
            Some(value) => Some(
                value
                    .as_f64()
                    .ok_or_else(|| format!("{key}: percentRemaining is not a number"))?,
            ),
        };
        let resets_at = match quota.get("resetsAt") {
            None => None,
            Some(value) => Some(
                value
                    .as_str()
                    .and_then(rfc3339)
                    .ok_or_else(|| format!("{key}: resetsAt is not a time"))?,
            ),
        };
        if let Some(left) = left
            && lowest.is_none_or(|(least, _)| left.total_cmp(&least).is_lt())
        {
            lowest = Some((left, resets_at));
        }
        let mut read = reading(
            QuotaView::key(id, Some(key)),
            quota_status,
            left,
            resets_at,
            at,
        );
        read.service = service.clone();
        read.label = reader_name(quota, "label");
        read.period_minutes = quota
            .get("periodMinutes")
            .and_then(Value::as_i64)
            .filter(|minutes| (1..=MAX_PERIOD_MINUTES).contains(minutes));
        readings.push(read);
    }
    let (left, resets_at) = match lowest {
        Some((left, resets_at)) => (Some(left), resets_at),
        None => (None, None),
    };
    readings.push(reading(id.to_string(), status, left, resets_at, at));
    Ok(readings)
}

/// A field of `object` that must be text.
fn text<'a>(object: &'a Value, field: &str) -> Result<&'a str, String> {
    object
        .get(field)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{field} is missing or not text"))
}

/// A name the feed gives for a reader, `None` when it is missing, empty or
/// not text: it never makes the entry unreadable.
fn reader_name(object: &Value, field: &str) -> Option<String> {
    let name = object.get(field)?.as_str()?.trim();
    (!name.is_empty()).then(|| name.to_string())
}

fn reading(
    provider: String,
    status: &str,
    left: Option<f64>,
    resets_at: Option<Timestamp>,
    at: Timestamp,
) -> QuotaReading {
    let status = match status {
        "healthy" | "warning" | "critical" | "depleted" => status,
        _ => "unknown",
    };
    QuotaReading {
        provider,
        status: status.to_string(),
        left: left.map(|left| left.floor() as i64),
        resets_at,
        at,
        source: "feed".to_string(),
        service: None,
        label: None,
        period_minutes: None,
        left_hundredths: left.map(|left| (left * 100.0).round() as i64),
    }
}

/// An RFC 3339 time, `YYYY-MM-DDTHH:MM:SS`, any fraction of a second
/// dropped, then `Z` or `±HH:MM`. The `T` and the `Z` may be lowercase.
fn rfc3339(text: &str) -> Option<Timestamp> {
    let (seconds, mut tail) = (text.get(..19)?, text.get(19..)?);
    let base = crate::store::parse_stamp(&format!("{}Z", seconds.to_ascii_uppercase()))?;
    if let Some(fraction) = tail.strip_prefix('.') {
        let digits = fraction.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            return None;
        }
        tail = &fraction[digits..];
    }
    let offset = match tail {
        "Z" | "z" => 0,
        _ => {
            let sign = match tail.get(..1)? {
                "+" => 1,
                "-" => -1,
                _ => return None,
            };
            // `HH:MM`: two digits each, hours under 24 and minutes under 60.
            let (hours, minutes) = tail.get(1..)?.split_once(':')?;
            let two = |part: &str, below: i64| {
                let digits = part.len() == 2 && part.bytes().all(|b| b.is_ascii_digit());
                digits
                    .then(|| part.parse::<i64>().ok())
                    .flatten()
                    .filter(|value| *value < below)
            };
            sign * (two(hours, 24)? * 60 + two(minutes, 60)?) * 60_000
        }
    };
    Some(Timestamp(base.0 - offset))
}

#[cfg(test)]
#[path = "quota_feed/tests.rs"]
mod tests;
