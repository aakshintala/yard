//! The quota feed (`docs/design/models.md`, section 2, "A feed"): read in
//! the background every `[quota] refresh_secs` while a ticket is open. A
//! tick starts a read and takes the one that finished; it never waits on
//! one, so no job start waits on the feed.

use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Duration;

use serde::Deserialize;

use crate::config::Quota;
use crate::ports::job_runner::QuotaView;
use crate::store::{QuotaReading, Store};
use crate::types::Timestamp;

/// Reads the feed at a URL: its body, or why it could not.
pub type Fetch = Arc<dyn Fn(&str) -> Result<String, String> + Send + Sync>;

/// The feed's reader, kept by the dispatcher across ticks.
pub struct Reader {
    fetch: Fetch,
    /// The read in flight, when one is.
    pending: Option<Receiver<Result<String, String>>>,
    /// When the last read started, on the clock's monotonic reading.
    last_start: Option<Duration>,
}

impl Reader {
    pub fn new(fetch: Fetch) -> Reader {
        Reader {
            fetch,
            pending: None,
            last_start: None,
        }
    }

    /// A reader that fetches over HTTP.
    pub fn live() -> Reader {
        Reader::new(Arc::new(get))
    }

    /// One tick's turn: store a read that finished, and start one when
    /// none is in flight, a feed is set, `refresh_secs` have passed since
    /// the last began and a ticket is open. A read that fails leaves the
    /// last readings, which age out.
    pub fn turn(&mut self, store: &Store, quota: &Quota, now: Duration) {
        if let Some(pending) = &self.pending {
            let body = match pending.try_recv() {
                Ok(body) => Some(body),
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => Some(Err("the read ended".to_string())),
            };
            self.pending = None;
            let stored = body.into_iter().map(|body| parse(&body?)).map(|readings| {
                store
                    .set_feed_readings(&readings?)
                    .map_err(|e| e.to_string())
            });
            for result in stored {
                if let Err(error) = result {
                    eprintln!("yardd: reading the quota feed: {error}");
                }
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
        std::thread::spawn(move || {
            let _ = send.send(fetch(&url));
        });
        self.pending = Some(receive);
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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Feed {
    #[allow(dead_code)]
    generated_at: String,
    providers: Vec<Provider>,
    #[serde(default)]
    disabled_provider_ids: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Provider {
    id: String,
    #[serde(default)]
    status: Option<String>,
    captured_at: String,
    #[serde(default)]
    quotas: Vec<Limit>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Limit {
    key: String,
    #[serde(default)]
    percent_remaining: Option<f64>,
    #[serde(default)]
    resets_at: Option<String>,
    #[serde(default)]
    status: Option<String>,
}

/// The readings a feed body gives (D-183-1): per provider one reading under
/// its `id`, with its status, the lowest percent left and that limit's
/// reset, and one under `<id>#<key>` for each of its quotas. A disabled
/// provider gives none. A body not of the feed's shape is an error.
pub fn parse(body: &str) -> Result<Vec<QuotaReading>, String> {
    let feed: Feed =
        serde_json::from_str(body).map_err(|e| format!("not the feed's shape: {e}"))?;
    let mut readings = Vec::new();
    for provider in feed.providers {
        if feed.disabled_provider_ids.contains(&provider.id) {
            continue;
        }
        let at = rfc3339(&provider.captured_at)
            .ok_or_else(|| format!("{}: capturedAt {:?}", provider.id, provider.captured_at))?;
        let mut limits = Vec::new();
        for limit in &provider.quotas {
            let reset = match &limit.resets_at {
                Some(text) => Some(
                    rfc3339(text).ok_or_else(|| format!("{}: resetsAt {text:?}", provider.id))?,
                ),
                None => None,
            };
            let left = limit.percent_remaining.map(|left| left.round() as i64);
            limits.push((left, reset));
            readings.push(reading(
                QuotaView::key(&provider.id, Some(&limit.key)),
                limit.status.as_deref(),
                left,
                reset,
                at,
            ));
        }
        let lowest = limits
            .iter()
            .filter(|(left, _)| left.is_some())
            .min_by_key(|(left, _)| *left);
        readings.push(reading(
            provider.id,
            provider.status.as_deref(),
            lowest.and_then(|(left, _)| *left),
            lowest.and_then(|(_, reset)| *reset),
            at,
        ));
    }
    Ok(readings)
}

fn reading(
    provider: String,
    status: Option<&str>,
    left: Option<i64>,
    resets_at: Option<Timestamp>,
    at: Timestamp,
) -> QuotaReading {
    let status = status
        .filter(|status| matches!(*status, "healthy" | "warning" | "critical" | "depleted"))
        .unwrap_or("unknown");
    QuotaReading {
        provider,
        status: status.to_string(),
        left,
        resets_at,
        at,
        source: "feed".to_string(),
    }
}

/// An RFC 3339 time, `YYYY-MM-DDTHH:MM:SS`, any fraction of a second
/// dropped, then `Z` or `±HH:MM`.
fn rfc3339(text: &str) -> Option<Timestamp> {
    let (seconds, mut tail) = (text.get(..19)?, text.get(19..)?);
    let base = crate::store::parse_stamp(&format!("{seconds}Z"))?;
    if let Some(fraction) = tail.strip_prefix('.') {
        let digits = fraction.bytes().take_while(u8::is_ascii_digit).count();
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
            let (hours, minutes) = tail.get(1..)?.split_once(':')?;
            let (hours, minutes): (i64, i64) = (hours.parse().ok()?, minutes.parse().ok()?);
            sign * (hours * 60 + minutes) * 60_000
        }
    };
    Some(Timestamp(base.0 - offset))
}

#[cfg(test)]
#[path = "quota_feed/tests.rs"]
mod tests;
