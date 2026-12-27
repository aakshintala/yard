//! One log line for each connection or request yardd drops or refuses, on
//! the worker listener, the Unix socket and the console listener
//! (`docs/contracts.md`, "Dropped connections").
//!
//! A line reads `yardd: dropped <peer>: <reason>`. A peer that retries in a
//! loop gets one line per peer and reason per [`WINDOW`]: the first drop in a
//! window logs at once, later ones in it are counted, and the next line for
//! that peer and reason ends with `(<n> more since <time>)`.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::store::format_stamp;
use crate::types::Timestamp;

/// How long one line stands for every drop of its peer and reason.
pub const WINDOW: Duration = Duration::from_secs(60);

/// Past this many peer and reason pairs, those whose window has ended and
/// that have no count to report are forgotten, so a scan from many addresses does not grow the table forever.
const KEPT: usize = 1024;

/// The open windows, by peer and reason, and where the lines go.
pub struct Drops {
    windows: Mutex<HashMap<(String, String), Window>>,
    now: Box<dyn Fn() -> Timestamp + Send + Sync>,
    /// Every line written, for a test to read.
    #[cfg(test)]
    lines: Mutex<Vec<String>>,
    /// Milliseconds a test has moved the clock on.
    #[cfg(test)]
    skew: std::sync::atomic::AtomicI64,
}

/// One peer and reason's window: when its last line was written, and how
/// many drops since then were not.
struct Window {
    start: Timestamp,
    more: u64,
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
    pub fn with_clock(now: impl Fn() -> Timestamp + Send + Sync + 'static) -> Drops {
        Drops {
            windows: Mutex::new(HashMap::new()),
            now: Box::new(now),
            #[cfg(test)]
            lines: Mutex::new(Vec::new()),
            #[cfg(test)]
            skew: std::sync::atomic::AtomicI64::new(0),
        }
    }

    /// Log that `peer` was dropped or refused for `reason`, unless a line
    /// for the same peer and reason was written less than [`WINDOW`] ago.
    /// The reason is matched up to its first `: `, so a detail after it (a
    /// size, a parse error) does not split the count.
    pub fn note(&self, peer: &str, reason: &str) {
        if let Some(line) = self.line(peer, reason) {
            eprintln!("{line}");
            #[cfg(test)]
            self.lines.lock().unwrap().push(line);
        }
    }

    /// The line [`Drops::note`] writes now, or `None` while the pair's
    /// window is open.
    fn line(&self, peer: &str, reason: &str) -> Option<String> {
        let now = (self.now)();
        #[cfg(test)]
        let now = Timestamp(now.0 + self.skew.load(std::sync::atomic::Ordering::SeqCst));
        let window = WINDOW.as_millis() as i64;
        let key = (
            peer.to_string(),
            reason.split(": ").next().unwrap_or(reason).to_string(),
        );
        let mut windows = self.windows.lock().unwrap_or_else(|e| e.into_inner());
        if windows.len() > KEPT {
            // A window with drops not yet reported stays, so its count is
            // not lost.
            windows.retain(|_, open| open.more > 0 || now.0 - open.start.0 < window);
        }
        let suffix = match windows.get_mut(&key) {
            Some(open) if now.0 - open.start.0 < window => {
                open.more += 1;
                return None;
            }
            Some(Window { start, more }) if *more > 0 => {
                format!(" ({more} more since {})", format_stamp(*start))
            }
            _ => String::new(),
        };
        windows.insert(
            key,
            Window {
                start: now,
                more: 0,
            },
        );
        Some(format!("yardd: dropped {peer}: {reason}{suffix}"))
    }

    /// Move the clock on by `by`, for a test that cannot hold the clock.
    #[cfg(test)]
    pub fn skip(&self, by: Duration) {
        self.skew
            .fetch_add(by.as_millis() as i64, std::sync::atomic::Ordering::SeqCst);
    }

    /// Every line written so far.
    #[cfg(test)]
    pub fn lines(&self) -> Vec<String> {
        self.lines.lock().unwrap().clone()
    }
}

/// A peer on a TCP listener by its address alone: the port changes with
/// each connection, so a peer that reconnects is still one peer.
pub fn tcp_peer(stream: &std::net::TcpStream) -> String {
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
        // A window with nothing counted ends with no count.
        at.fetch_add(WINDOW.as_millis() as i64, Ordering::SeqCst);
        drops.note("10.0.0.5", "malformed register: expected value");
        assert_eq!(
            drops.lines()[4],
            "yardd: dropped 10.0.0.5: malformed register: expected value"
        );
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
        assert_eq!(drops.lines().iter().filter(|line| line.contains("1 more since")).count(), KEPT + 1);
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
    fn a_count_not_yet_reported_survives_the_table_being_pruned() {
        let (drops, at) = clocked();
        drops.note("busy", "reason");
        drops.note("busy", "reason");
        for peer in 0..=KEPT {
            drops.note(&peer.to_string(), "reason");
        }
        at.fetch_add(WINDOW.as_millis() as i64, Ordering::SeqCst);
        drops.note("busy", "reason");
        let last = drops.lines().pop().unwrap();
        assert_eq!(
            last,
            "yardd: dropped busy: reason (1 more since 2026-12-15T10:00:00Z)"
        );
    }
}
