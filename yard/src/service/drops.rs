//! One log line for each connection or request yardd drops or refuses, on
//! the worker listener, the Unix socket and the console listener
//! (`docs/contracts.md`, "Dropped connections").
//!
//! A line reads `yardd: dropped <peer>: <reason>`. A peer that retries in a
//! loop gets one line per peer and reason per [`WINDOW`]: the first drop in a
//! window logs at once and later ones are counted. On a later drop, expired
//! windows are reported and removed. At capacity the oldest is reported and
//! removed before a new one is kept.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::store::format_stamp;
use crate::types::Timestamp;

/// How long one line stands for every drop of its peer and reason.
pub(crate) const WINDOW: Duration = Duration::from_secs(60);

/// The maximum number of peer and reason windows retained.
const KEPT: usize = 1024;

/// The open windows, by peer and reason, and where the lines go.
pub(crate) struct Drops {
    windows: Mutex<HashMap<(String, String), Window>>,
    reported: Mutex<HashMap<(String, String), (Timestamp, u64)>>,
    now: Box<dyn Fn() -> Timestamp + Send + Sync>,
    /// Every line written, for a test to read.
    #[cfg(test)]
    lines: Mutex<Vec<String>>,
    /// Milliseconds a test has moved the clock on.
    #[cfg(test)]
    skew: std::sync::atomic::AtomicI64,
    next_order: std::sync::atomic::AtomicU64,
}

/// One peer and reason's window: when its last line was written, and how
/// many drops since then were not.
struct Window {
    start: Timestamp,
    more: u64,
    peer: String,
    reason: String,
    order: u64,
}

impl Default for Drops {
    fn default() -> Drops {
        Drops::with_clock(|| {
            let ms = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |since| since.as_millis() as i64);
            Timestamp(ms)
        })
    }
}

impl Drops {
    /// Drops that read the time from `now`.
    pub(crate) fn with_clock(now: impl Fn() -> Timestamp + Send + Sync + 'static) -> Drops {
        Drops {
            windows: Mutex::new(HashMap::new()),
            reported: Mutex::new(HashMap::new()),
            now: Box::new(now),
            #[cfg(test)]
            lines: Mutex::new(Vec::new()),
            #[cfg(test)]
            skew: std::sync::atomic::AtomicI64::new(0),
            next_order: std::sync::atomic::AtomicU64::new(0),
        }
    }

    /// Log that `peer` was dropped or refused for `reason`, unless a line
    /// for the same peer and reason was written less than [`WINDOW`] ago.
    /// The reason is matched up to its first `: `, so a detail after it (a
    /// size, a parse error) does not split the count.
    pub(crate) fn note(&self, peer: &str, reason: &str) {
        self.note_key(peer, reason, peer, reason);
    }

    /// Keep a separate key when a displayed detail should not split a count.
    pub(super) fn note_key(&self, peer: &str, reason: &str, key_peer: &str, key_reason: &str) {
        let now = (self.now)();
        #[cfg(test)]
        let now = Timestamp(now.0 + self.skew.load(std::sync::atomic::Ordering::SeqCst));
        let key = (
            key_peer.to_string(),
            key_reason
                .split(": ")
                .next()
                .unwrap_or(key_reason)
                .to_string(),
        );
        let mut windows = self.windows.lock().unwrap_or_else(|e| e.into_inner());
        let mut reported = self.reported.lock().unwrap_or_else(|e| e.into_inner());
        reported.retain(|_, (start, _)| now.0.saturating_sub(start.0) < WINDOW.as_millis() as i64);
        let mut expired: Vec<_> = windows
            .iter()
            .filter(|(_, open)| now.0.saturating_sub(open.start.0) >= WINDOW.as_millis() as i64)
            .map(|(key, open)| (open.order, key.clone()))
            .collect();
        expired.sort_unstable();
        for (_, old_key) in expired {
            if let Some(old) = windows.remove(&old_key) {
                self.report(&old);
                let order = self
                    .next_order
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                reported.insert(old_key, (now, order));
            }
        }
        if let Some(open) = windows.get_mut(&key) {
            open.more += 1;
            return;
        }
        let previous = reported.remove(&key);
        if windows.len() + reported.len() >= KEPT {
            if let Some(oldest) = reported
                .iter()
                .min_by_key(|(_, (_, order))| order)
                .map(|(key, _)| key.clone())
            {
                reported.remove(&oldest);
            } else if let Some(oldest) = windows
                .iter()
                .min_by_key(|(_, open)| open.order)
                .map(|(key, _)| key.clone())
                && let Some(old) = windows.remove(&oldest)
            {
                self.report(&old);
            }
        }
        let open = Window {
            start: previous.as_ref().map_or(now, |(start, _)| *start),
            more: 0,
            peer: peer.to_string(),
            reason: reason.to_string(),
            order: self
                .next_order
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        };
        if previous.is_none() {
            self.write_line(format!("yardd: dropped {peer}: {reason}"));
        }
        windows.insert(key, open);
    }

    fn report(&self, open: &Window) {
        self.write_line(format!(
            "yardd: dropped {}: {} ({} more since {})",
            open.peer,
            open.reason,
            open.more,
            format_stamp(open.start)
        ));
    }

    fn write_line(&self, line: String) {
        eprintln!("{line}");
        #[cfg(test)]
        self.lines.lock().unwrap().push(line);
    }

    /// Move the clock on by `by`, for a test that cannot hold the clock.
    #[cfg(test)]
    pub(crate) fn skip(&self, by: Duration) {
        self.skew
            .fetch_add(by.as_millis() as i64, std::sync::atomic::Ordering::SeqCst);
    }

    /// Every line written so far.
    #[cfg(test)]
    pub(crate) fn lines(&self) -> Vec<String> {
        self.lines.lock().unwrap().clone()
    }
}

/// A peer on a TCP listener by its address alone: the port changes with
/// each connection, so a peer that reconnects is still one peer.
pub(crate) fn tcp_peer(stream: &std::net::TcpStream) -> String {
    stream
        .peer_addr()
        .map_or_else(|_| "unknown".to_string(), |addr| addr.ip().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicI64, Ordering};

    /// Drops on a clock the test moves, starting at 2026-12-15T10:00:00Z.
    fn clocked() -> (Drops, Arc<AtomicI64>) {
        let at = Arc::new(AtomicI64::new(1_797_328_800_000));
        let read = at.clone();
        (
            Drops::with_clock(move || Timestamp(read.load(Ordering::SeqCst))),
            at,
        )
    }

    #[test]
    fn one_line_per_peer_and_reason_per_window_then_the_count() {
        let (drops, at) = clocked();
        drops.note("10.0.0.5", "malformed register: expected value");
        assert_eq!(
            drops.lines(),
            ["yardd: dropped 10.0.0.5: malformed register: expected value"]
        );
        // The same reason with another detail, in the window: counted.
        at.fetch_add(10_000, Ordering::SeqCst);
        drops.note("10.0.0.5", "malformed register: trailing characters");
        drops.note("10.0.0.5", "malformed register: expected value");
        assert_eq!(drops.lines().len(), 1);
        // Another peer, or another reason, has its own window.
        drops.note("10.0.0.6", "malformed register: expected value");
        drops.note("10.0.0.5", "closed before sending a register");
        assert_eq!(drops.lines().len(), 3);
        // After the window: one line, with the count since the last one.
        at.fetch_add(WINDOW.as_millis() as i64, Ordering::SeqCst);
        drops.note("10.0.0.5", "malformed register: expected value");
        assert_eq!(
            drops.lines()[3],
            "yardd: dropped 10.0.0.5: malformed register: expected value \
             (2 more since 2026-12-15T10:00:00Z)"
        );
        // The next window is reported even if it had no repeats.
        at.fetch_add(WINDOW.as_millis() as i64, Ordering::SeqCst);
        drops.note("10.0.0.5", "malformed register: expected value");
        assert!(drops.lines().contains(&"yardd: dropped 10.0.0.5: malformed register: expected value (0 more since 2026-12-15T10:01:10Z)".to_string()));
    }

    #[test]
    fn expired_repeated_windows_are_removed_and_reported() {
        let (drops, at) = clocked();
        for peer in 0..=KEPT {
            drops.note(&peer.to_string(), "reason");
            drops.note(&peer.to_string(), "reason");
        }
        at.fetch_add(WINDOW.as_millis() as i64, Ordering::SeqCst);
        drops.note("trigger", "reason");
        assert_eq!(drops.windows.lock().unwrap().len(), 1);
        assert!(drops.windows.lock().unwrap().len() + drops.reported.lock().unwrap().len() <= KEPT);
        assert_eq!(
            drops
                .lines()
                .iter()
                .filter(|line| line.contains("1 more since"))
                .count(),
            KEPT + 1
        );
    }

    #[test]
    fn oldest_window_is_reported_at_capacity() {
        let (drops, at) = clocked();
        drops.note("oldest", "reason");
        drops.note("oldest", "reason");
        at.fetch_add(1, Ordering::SeqCst);
        for peer in 0..KEPT {
            drops.note(&peer.to_string(), "reason");
        }
        assert_eq!(drops.windows.lock().unwrap().len(), KEPT);
        assert!(drops.lines().iter().any(
            |line| line == "yardd: dropped oldest: reason (1 more since 2026-12-15T10:00:00Z)"
        ));
    }

    #[test]
    fn ended_windows_are_forgotten_past_the_table_size() {
        let (drops, at) = clocked();
        for peer in 0..=KEPT {
            drops.note(&peer.to_string(), "reason");
        }
        at.fetch_add(WINDOW.as_millis() as i64, Ordering::SeqCst);
        drops.note("last", "reason");
        assert_eq!(drops.windows.lock().unwrap().len(), 1);
    }

    #[test]
    fn a_window_without_repeats_is_reported_on_eviction() {
        let (drops, _) = clocked();
        drops.note("quiet", "reason");
        for peer in 0..KEPT {
            drops.note(&peer.to_string(), "reason");
        }
        assert!(drops.lines().contains(
            &"yardd: dropped quiet: reason (0 more since 2026-12-15T10:00:00Z)".to_string()
        ));
    }
}
