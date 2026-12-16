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
            // Each read also records the subscriptions' readings for Fuel
            // (console-api.md, System), at most every 15 minutes each.
            let stored = body.into_iter().map(|body| parse(&body?)).map(|readings| {
                let readings = readings?;
                store
                    .set_feed_readings(&readings)
                    .and_then(|()| store.record_quota_history(&readings))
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

/// The feed's shape (D-183-1): every field named is required, so a body
/// missing one is a failed read that leaves the last readings standing.
/// Fields not named are ignored.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Feed {
    generated_at: String,
    providers: Vec<Provider>,
    disabled_provider_ids: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Provider {
    id: String,
    status: String,
    captured_at: String,
    quotas: Vec<Limit>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Limit {
    key: String,
    percent_remaining: f64,
    resets_at: String,
    status: String,
}

/// The readings a feed body gives (D-183-1): per provider one reading under
/// its `id`, with its status, the lowest percent left and that limit's
/// reset, and one under `<id>#<key>` for each of its quotas. The tightest
/// limit is chosen on the percent as the feed gives it; a reading keeps
/// its whole part, so a floor read against it is never passed by rounding
/// up. A disabled provider gives none, but is validated like the rest. A
/// body not of the feed's shape is an error.
pub fn parse(body: &str) -> Result<Vec<QuotaReading>, String> {
    let feed: Feed =
        serde_json::from_str(body).map_err(|e| format!("not the feed's shape: {e}"))?;
    rfc3339(&feed.generated_at)
        .ok_or_else(|| format!("generatedAt {:?} is not a time", feed.generated_at))?;
    let mut readings = Vec::new();
    for provider in feed.providers {
        let at = rfc3339(&provider.captured_at)
            .ok_or_else(|| format!("{}: capturedAt {:?}", provider.id, provider.captured_at))?;
        let mut limits = Vec::new();
        let mut own = Vec::new();
        for limit in &provider.quotas {
            let reset = rfc3339(&limit.resets_at)
                .ok_or_else(|| format!("{}: resetsAt {:?}", provider.id, limit.resets_at))?;
            if !limit.percent_remaining.is_finite() {
                return Err(format!("{}: percentRemaining is not a number", provider.id));
            }
            limits.push((limit.percent_remaining, reset));
            own.push(reading(
                QuotaView::key(&provider.id, Some(&limit.key)),
                &limit.status,
                Some(limit.percent_remaining),
                Some(reset),
                at,
            ));
        }
        if feed.disabled_provider_ids.contains(&provider.id) {
            continue;
        }
        readings.append(&mut own);
        let lowest = limits.iter().min_by(|a, b| a.0.total_cmp(&b.0));
        readings.push(reading(
            provider.id,
            &provider.status,
            lowest.map(|(left, _)| *left),
            lowest.map(|(_, reset)| *reset),
            at,
        ));
    }
    Ok(readings)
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
